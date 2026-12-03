#!/usr/bin/env node
// skills@c6f9609 (managed by skills/sync.sh, edit it there)
// check_web_layers.mjs: server code must not leak into the browser bundle.
//
// Usage:  node scripts/check_web_layers.mjs [base-ref]   files changed since base (default origin/main)
//         node scripts/check_web_layers.mjs --all        every file
//         node scripts/check_web_layers.mjs --file <p>   one file (for hooks); may be repeated
//   --env-module <path>    also check process.env reads (rule 3); repeat it or separate with commas
//   --admin-module <path>  name the module that builds the service-role client (default: detected)
// A module path that is not a file is exit 2.
// The app root is the nearest folder with package.json, searched upwards from the --file path, or
// from the current directory (up to the git root). Module paths are relative to the app root.
// Exit:   0 clean, 1 violations, 2 cannot run (unknown option, module file or base ref missing,
//         no merge base (shallow clone), not a git repo)
// Escape: `// web-layers-ok: <reason>` on the line or the line above (reason required).
// Warnings (stderr, never change the exit code): tsconfig.json unreadable, an aliased import that
// resolves to no file.
//
// Rules:
//   1. A "use client" file never reaches a server-only module through value imports
//      (import, export from, import(), require()). Server-only: imports "server-only",
//      next/headers or a node builtin (all but assert, buffer, events, path, process, punycode,
//      querystring, stream, string_decoder, timers, url, util; crypto counts; a bare name that
//      resolves to a local file is that file, node: always counts), reads a
//      non-NEXT_PUBLIC_ process.env value in code, not in a string (process.env.X,
//      process.env["X"], const { X } = process.env), or is a listed --env-module not named
//      *.public.*. A "use server" file is an RPC boundary and is not followed; type-only imports
//      (import type, typeof import()) are erased and not followed either. In diff mode a client
//      file is reported when it, or a module it reaches that is server-only or leaks, changed,
//      with the chain through the change: an old leak in the same file does not hide a new one.
//   2. The admin (service-role) client is used only in cron, webhook and script paths
//      (app/api/cron/, app/api/webhook(s)/, lib/cron/, each also under src/; scripts/, supabase/,
//      e2e/: browser test setup mints sessions with it and is never bundled).
//      The admin module is the one that imports a @supabase/ package and reads the service-role
//      or secret key (x.KEY, x["KEY"], const { KEY } = process.env or = env) (or --admin-module);
//      its exports that reach the key are followed through imports, aliases and re-exports,
//      whatever they are called.
//   3. (--env-module) process.env is read only in the listed env modules and in tool config
//      (next.config and the TOOL_FILE list of check_web_release.mjs: *.setup.*, vite, vitest,
//      jest, eslint, drizzle, open-next, hardhat ... config), instrumentation, test (*.test.*, *.spec.*, e2e/) and scripts/
//      files. Elsewhere only the names Next sets itself may be read, as literal
//      process.env.NODE_ENV / NEXT_RUNTIME / NEXT_PHASE. A sentry.*.config file is not exempt: it
//      imports the env module. A listed module named *.public.ts is the client-safe one: it may
//      hold only literal process.env.NEXT_PUBLIC_X reads (and NODE_ENV). Every other listed
//      module is the server one and must import "server-only".
//   4. A "use server" file never hands a caught error's text to the client: no
//      `message: <err>.message` (also behind `?.`, `!`, `??`, a ternary, `${}`, a cast
//      `(e as Error).message`, and wrapped over lines up to its closing `,` or `}`), no
//      `message: String(<err>)` or `${<err>}`, and no `new Error(<err>.message)`. <err> is e, ex,
//      err, error, *Error, *Err, cause, reason, or a name the file binds with `catch (x)` or
//      `{ error: x } =` (cause and reason count only before .message), also with a member chain
//      (err.response?.data?.message, (e as AxiosError).response.data.message); user data such as parsed.data.message, a Zod issue.message
//      or error.errors[0].message passes. String contents and lines with a console.* / logger.* /
//      Sentry.* call are not matched. In diff and --file mode only added lines count (diff: since
//      the merge base; --file: since HEAD, an untracked file whole); --all checks every line.
//      Not caught: shorthand `{ message }`, another key (`error: e.message`), a comma inside a
//      string before `.message`, a .message on a value not named as an error (a response body:
//      `body.message`; the same trade as parsed.data.message), a provider's error array
//      (`err.response.data.errors[0].message`, skipped with Zod's). Known false positive: a
//      `message:` key on its own line inside a multi-line log call is reported; put it on the
//      call's line or use an escape. A line thousands of characters long with many error-named
//      segments (`message: e.e.e…`) takes quadratic time; normal code is far below that.
//      A renamed or moved file counts as new, so its first edit checks it whole.
import { execFileSync } from "node:child_process";
import { existsSync, readFileSync, readdirSync, realpathSync, statSync } from "node:fs";
import { builtinModules } from "node:module";
import { basename, dirname, isAbsolute, join, relative, resolve, sep } from "node:path";

const ME = "check_web_layers";
const stop = (msg) => { console.error(`${ME}: ${msg}`); process.exit(2); };
const warned = new Set();
const warn = (msg) => { if (!warned.has(msg)) { warned.add(msg); console.error(`${ME}: warning: ${msg}`); } };

const flags = { "--env-module": [], "--admin-module": [], "--file": [] };
const positional = [];
let all = false;
for (let argv = process.argv.slice(2), i = 0; i < argv.length; i++) {
  let a = argv[i], v;
  const eq = a.startsWith("--") ? a.indexOf("=") : -1;
  if (eq !== -1) { v = a.slice(eq + 1); a = a.slice(0, eq); }
  if (a === "--all") all = true;
  else if (a in flags) {
    v ??= argv[++i];
    if (!v || v.startsWith("--")) stop(`${a} needs a value`);
    flags[a].push(v);
  } else if (a.startsWith("--")) stop(`unknown option ${a}`);
  else positional.push(a);
}
const base = positional[0] ?? "origin/main";

const real = (p) => { try { return realpathSync(p); } catch { return resolve(p); } };
const fileArgs = flags["--file"].map((f) => join(real(dirname(resolve(f))), basename(f)));
const startDir = fileArgs.length ? dirname(fileArgs[0]) : real(process.cwd());
const git = (...a) => execFileSync("git", a, { encoding: "utf8", maxBuffer: 64 << 20, stdio: ["ignore", "pipe", "ignore"] }).trim();
let gitRoot = null;
try { gitRoot = resolve(git("-C", startDir, "rev-parse", "--show-toplevel")); } catch { /* not a git repo: --all and --file still work */ }
const samePath = (a, b) => (process.platform === "win32" ? a.toLowerCase() === b.toLowerCase() : a === b);
// the app root: nearest folder with package.json, up to the git root
let root = startDir;
while (!existsSync(join(root, "package.json"))) {
  const up = dirname(root);
  if ((gitRoot && samePath(root, gitRoot)) || up === root) { root = gitRoot ?? startDir; break; }
  root = up;
}
const rel = (p) => relative(root, p).split(sep).join("/");
const modList = (name) => flags[name].flatMap((v) => v.split(",")).map((s) => s.trim()).filter(Boolean).map((p) => {
  const abs = isAbsolute(p) ? p : resolve(root, p);
  if (!isFile(abs)) stop(`${name} ${p}: file not found (paths are relative to the app root)`);
  return rel(abs);
});
const envModules = modList("--env-module");
const adminModules = modList("--admin-module");
const PUBLIC_ENV = /\.public\.[cm]?[jt]s$/;

const EXT = [".ts", ".tsx", ".mts", ".cts", ".js", ".jsx", ".mjs", ".cjs"];
const SKIP = new Set(["node_modules", "dist", "build", "coverage"]);
const ADMIN_PATHS = [/^(src\/)?app\/(\([^/]+\)\/)*api\/(cron|webhooks?)\//, /^(src\/)?lib\/cron\//, /^scripts\//, /^supabase\//, /^e2e\//];
// x.SERVICE_ROLE_KEY · x["SERVICE_ROLE_KEY"] · const { SUPABASE_SECRET_KEY } = process.env (or = env)
const ADMIN_KEY = /(?:\.|\[\s*["'`])\w*(?:SERVICE_ROLE|SUPABASE_SECRET|serviceRole|supabaseSecret)\w*|\{[^{}]*\b\w*(?:SERVICE_ROLE|SUPABASE_SECRET|serviceRole|supabaseSecret)\w*[^{}]*\}\s*=(?![=>])/;
// tool config: the TOOL_FILE list of check_web_release.mjs, plus next.config (keep the two equal)
const TOOL_FILE = /\.(test|spec)\.|\.d\.[cm]?ts$|^(next|vitest|vite|jest|playwright|cypress|eslint|prettier|postcss|tailwind|commitlint|lint-staged|knip|drizzle|open-next|hardhat)\.config\.|\.setup\.[cm]?[jt]sx?$/;
const ENV_FREE = /^(src\/)?instrumentation(-client)?\.[cm]?[jt]s$|^(scripts|e2e)\//;
const envFree = (r) => TOOL_FILE.test(basename(r)) || ENV_FREE.test(r);
// names Next sets itself and replaces at build time: read as literals, never a secret
const BUILD_ENV = /^(NODE_ENV|NEXT_RUNTIME|NEXT_PHASE)$/;
const secretName = (n) => !/^NEXT_PUBLIC_/.test(n) && !BUILD_ENV.test(n);
// process.env.X · process.env["X"] · process.env[`X`] · const { X, Y: y } = process.env;
// only where the match starts in code, not in a string that mentions it
function readsSecret(code, bare) {
  const live = (m) => bare[m.index] === code[m.index];
  for (const m of code.matchAll(/process\.env(?:\??\.|\[\s*["'`])([A-Z_][A-Z0-9_]*)/g)) if (live(m) && secretName(m[1])) return true;
  for (const m of code.matchAll(/\{([^{}]*)\}\s*=\s*process\.env\b/g)) {
    if (live(m) && m[1].split(",").some((p) => { const n = p.trim().match(/^([A-Z_][A-Z0-9_]*)/)?.[1]; return n && secretName(n); })) return true;
  }
  return false;
}
// every node builtin is server-only except the few bundlers polyfill and browser code uses
// (Buffer, EventEmitter, path, url); crypto is not among them: in client code it means a secret.
// A bare builtin name that resolves to a local file (baseUrl with a constants/ folder) is that file.
const BROWSER_OK = new Set(["assert", "buffer", "events", "path", "process", "punycode", "querystring", "stream", "string_decoder", "timers", "url", "util"]);
const NO_BROWSER = new Set(builtinModules.map((s) => s.split("/")[0]).filter((s) => !BROWSER_OK.has(s)));
const serverSpec = (from, s) => s === "server-only" || s === "next/headers" || s.startsWith("node:") || (NO_BROWSER.has(s.split("/")[0]) && !resolveSpec(from, s));
const ASSET = /\.(css|scss|sass|less|svg|png|jpe?g|gif|webp|avif|ico|json|mdx?|woff2?|ttf|otf|txt|graphql|gql|sql|wasm|mp[34]|webm|pdf|ya?ml)$/;

// rule 4: error text leaving a "use server" file (on the view with strings and comments blanked).
// The subject must look like an error, so user data (parsed.data.message, a Zod issue.message)
// passes: e, err, error, *Error, cause, reason, or a name the file binds with catch (x) or
// { error: x } =; also cast or bracketed: (e as Error).message, err[k]!.message. No plurals:
// a Zod v3 parsed.error.errors[0].message is the field's own sentence.
const WHOLE_NAMES = "e|ex|err|error|[\\w$]*(?:Error|Err)";
const ERR_NAMES = `${WHOLE_NAMES}|cause|reason`;
function errorText(bare) {
  const own = new Set();
  for (const m of bare.matchAll(/\bcatch\s*\(\s*\(?\s*([\w$]+)/g)) own.add(esc(m[1]));
  for (const m of bare.matchAll(/\{[^{}]*\berror\s*:\s*([\w$]+)[^{}]*\}\s*=/g)) own.add(esc(m[1]));
  const n = `(?<![\\w$])(?:${[ERR_NAMES, ...own].join("|")})`;
  // String(x) and ${x} take any value, so a user's reason or cause must not count there
  const whole = `(?<![\\w$])(?:${[WHOLE_NAMES, ...own].join("|")})`;
  // after the error name, bare or cast, a member chain may follow (err.response?.data?.message),
  // but not the Zod segments issues / errors, whose messages are the field's own sentence.
  // Whitespace sits in one place per segment and in the cast: two quantifiers in a row that both
  // take spaces backtrack exponentially (cubic in the cast).
  const subj = `(?:\\(\\s*${n}(?:\\s+as\\b[^()]*|\\s*)\\)|${n})(?:\\s*\\[[^\\]]*\\]|\\s*(?:!\\s*)?\\??\\.\\s*(?!(?:issues|errors|message)\\b)[\\w$]+)*\\s*(?:!\\s*)?\\??\\.\\s*message\\b`;
  return [
    [new RegExp(`\\bmessage\\s*:\\s*[^,}]*${subj}`), "returns a caught error's .message to the client; it shows table, constraint or provider text → log the raw error and return a mapped sentence"],
    [new RegExp(`\\bmessage\\s*:\\s*[^,}]*(?:\\bString\\s*\\(\\s*${whole}\\s*\\)|\\$\\{\\s*${whole}\\s*\\})`), "returns a caught error's text (String(e), ${e}) to the client; it shows table, constraint or provider text → log the raw error and return a mapped sentence"],
    [new RegExp(`\\bnew\\s+Error\\s*\\(\\s*(?:\`[^\`]*\\$\\{\\s*)?${subj}`), "wraps a caught error's .message in a new Error; it drops the code and stack, and an outer catch usually returns its .message → rethrow the error itself, or map it here"],
  ];
}
// the line where a `message:` value or a `new Error(` argument ends (prettier wraps long ones)
const VALUE_START = /\bmessage\s*:|\bnew\s+Error\s*\(/g;
function valueEnd(bl, n) {
  let end = n;
  for (const m of bl[n].matchAll(VALUE_START)) {
    let depth = 0, l = n, c = m.index + m[0].length;
    for (; l < bl.length && l <= n + 8; l++, c = 0) {
      const s = bl[l];
      for (; c < s.length; c++) {
        if ("([{".includes(s[c])) depth++;
        else if (")]}".includes(s[c]) && depth-- === 0) break;
        else if ((s[c] === "," || s[c] === ";") && depth === 0) break;
      }
      if (c < s.length) break;
    }
    end = Math.max(end, Math.min(l, bl.length - 1));
  }
  return end;
}
const LOG_CALL = /\b(console|logger|Sentry)\s*\.\s*\w+\s*\(/;
const ESCAPE = /web-layers-ok:\s*\S/;
const esc = (s) => s.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");

// Views of a source text, all the same length with newlines kept: `code` has comments blanked,
// `bare` also has string, template and regex contents blanked, `str` keeps string contents only.
// Strings end at the line end, templates track ${ } nesting, so a "/*" inside a string is text.
// A backtick that is copy and not a template start (JSX text: "the ` key") stays code: with `jsx`
// one that follows no operator, keyword or tag, and in any file one whose template never closes.
const JSX_FILE = /\.([jt]sx|js)$/;
const TPL_KEYWORD = /(^|[^\w$.])(return|typeof|case|void|throw|in|of|do|else|yield|await|default|extends|as)$/;
function scan(src, jsx = false) {
  const code = [], bare = [], str = [];
  const put = (c, k) => { // k: 0 code, 1 delimiter, 2 string content, 3 comment, 4 regex content
    const nl = c === "\n" || c === "\r";
    code.push(k === 3 && !nl ? " " : c);
    bare.push(k >= 2 && !nl ? " " : c);
    str.push(k === 2 || nl ? c : " ");
  };
  const tpl = []; // brace depth per open ${
  const n = src.length;
  let inTpl = false, last = "";
  const text = new Set(); // offsets of backticks that are copy
  let open = null; // the outermost open template: { i, last }
  const opens = (i) => {
    if (text.has(i)) return false;
    if (!jsx || last === "" || /[\w$)\]]/.test(src[i - 1]) || "(,=:[!&|?{;+*%<^~-".includes(last)) return true;
    const before = src.slice(Math.max(0, i - 200), i).trimEnd();
    return before.endsWith("=>") || TPL_KEYWORD.test(before);
  };
  for (let i = 0; ; ) {
    if (i >= n) {
      if (!open || !(inTpl || tpl.length)) break;
      // never closed: read that backtick as text and scan again from there
      text.add(open.i); code.length = bare.length = str.length = i = open.i;
      last = open.last; tpl.length = 0; inTpl = false; open = null;
      continue;
    }
    const c = src[i], d = src[i + 1];
    if (inTpl) {
      if (c === "\\" && i + 1 < n) { put(c, 2); put(d, 2); i += 2; }
      else if (c === "`") { put(c, 1); inTpl = false; last = c; i++; if (!tpl.length) open = null; }
      else if (c === "$" && d === "{") { put(c, 1); put(d, 1); tpl.push(0); inTpl = false; last = "{"; i += 2; }
      else { put(c, 2); i++; }
      continue;
    }
    if (c === "/" && d === "/" && src[i - 1] !== ":") { while (i < n && src[i] !== "\n") put(src[i++], 3); continue; }
    if (c === "/" && d === "*") {
      const e = src.indexOf("*/", i + 2), end = e === -1 ? n : e + 2;
      while (i < end) put(src[i++], 3);
      continue;
    }
    // jsx: an apostrophe after a letter is copy ("don't"), not a string
    if ((c === '"' || c === "'") && !(jsx && c === "'" && /[A-Za-z]/.test(src[i - 1] ?? ""))) {
      put(c, 1); i++;
      while (i < n && src[i] !== c && src[i] !== "\n") {
        if (src[i] === "\\" && i + 1 < n && src[i + 1] !== "\n") put(src[i++], 2);
        put(src[i++], 2);
      }
      if (src[i] === c) put(src[i++], 1);
      last = c;
      continue;
    }
    if (c === "`" && opens(i)) { if (!tpl.length) open = { i, last }; put(c, 1); inTpl = true; i++; continue; }
    if (c === "/" && (last === "" || "(,=:[!&|?{;".includes(last) || /(^|[^\w$.])(return|typeof|case|void|throw|in|of|do|else|yield|await)\s*$/.test(src.slice(Math.max(0, i - 12), i)))) {
      put(c, 1); i++;
      let cls = false;
      while (i < n && src[i] !== "\n" && (cls || src[i] !== "/")) {
        if (src[i] === "\\" && i + 1 < n && src[i + 1] !== "\n") put(src[i++], 4);
        else if (src[i] === "[") cls = true;
        else if (src[i] === "]") cls = false;
        put(src[i++], 4);
      }
      if (src[i] === "/") put(src[i++], 1);
      last = "/";
      continue;
    }
    if (tpl.length) {
      if (c === "{") tpl[tpl.length - 1]++;
      else if (c === "}") {
        if (tpl[tpl.length - 1] === 0) { tpl.pop(); put(c, 1); inTpl = true; i++; continue; }
        tpl[tpl.length - 1]--;
      }
    }
    put(c, 0);
    if (c > " ") last = c;
    i++;
  }
  return { code: code.join(""), bare: bare.join(""), str: str.join("") };
}

// code files under dir; a broken symlink is skipped, a symlinked folder is not entered
function walk(dir, out = []) {
  let entries = [];
  try { entries = readdirSync(dir, { withFileTypes: true }); } catch { return out; }
  for (const e of entries) {
    if (SKIP.has(e.name) || e.name.startsWith(".")) continue;
    const p = join(dir, e.name);
    if (e.isDirectory()) { walk(p, out); continue; }
    if (!EXT.some((x) => e.name.endsWith(x)) || /\.d\.[cm]?ts$/.test(e.name)) continue;
    if (e.isFile() || (e.isSymbolicLink() && isFile(p))) out.push(p);
  }
  return out;
}
function isFile(p) { try { return statSync(p).isFile(); } catch { return false; } }

// JSON with comments and trailing commas (tsconfig), string-aware
function parseJsonc(text) {
  const pass = (s, drop) => {
    let out = "";
    for (let i = 0; i < s.length; ) {
      if (s[i] === '"') {
        let j = i + 1;
        while (j < s.length && s[j] !== '"') j += s[j] === "\\" ? 2 : 1;
        out += s.slice(i, j + 1); i = j + 1;
      } else { const skip = drop(s, i); if (skip) i += skip; else out += s[i++]; }
    }
    return out;
  };
  const noComments = pass(text.replace(/^﻿/, ""), (s, i) => {
    if (s[i] !== "/") return 0;
    if (s[i + 1] === "/") { const e = s.indexOf("\n", i); return (e === -1 ? s.length : e) - i; }
    if (s[i + 1] === "*") { const e = s.indexOf("*/", i + 2); return (e === -1 ? s.length : e + 2) - i; }
    return 0;
  });
  return JSON.parse(pass(noComments, (s, i) => (s[i] === "," && /^,\s*[}\]]/.test(s.slice(i)) ? 1 : 0)));
}

// compilerOptions.baseUrl and paths of a tsconfig, following "extends" (a later one wins)
function loadTsconfig(file, depth = 0) {
  const json = parseJsonc(readFileSync(file, "utf8"));
  let acc = {};
  for (const e of [json.extends ?? []].flat()) {
    const dir = dirname(file);
    const cands = [];
    if (e.startsWith(".") || isAbsolute(e)) cands.push(resolve(dir, e));
    else for (let d = dir; ; d = dirname(d)) { cands.push(join(d, "node_modules", e)); if (dirname(d) === d) break; }
    const hit = cands.flatMap((c) => [c, c + ".json", join(c, "tsconfig.json")]).find(isFile);
    try {
      if (!hit || depth > 8) throw new Error("not found");
      acc = { ...acc, ...loadTsconfig(hit, depth + 1) };
    } catch (err) { warn(`${rel(file)}: extends "${e}" could not be read (${err.message}); its paths are not used`); }
  }
  const co = json.compilerOptions ?? {};
  if (typeof co.baseUrl === "string") acc.baseUrl = resolve(dirname(file), co.baseUrl);
  if (co.paths && typeof co.paths === "object") { acc.paths = co.paths; acc.pathsDir = dirname(file); }
  return acc;
}

// aliases: [prefix, [target dirs]] for "x/*" keys, [name, [files], true] for exact keys
let aliases = [];
const tsconfig = ["tsconfig.json", "jsconfig.json"].map((f) => join(root, f)).find(isFile);
const fallback = () => { aliases = [["@/", [root, join(root, "src")]]]; };
if (!tsconfig) fallback();
else {
  try {
    const t = loadTsconfig(tsconfig);
    const baseDir = t.baseUrl ?? t.pathsDir ?? root;
    for (const [k, v] of Object.entries(t.paths ?? {})) {
      const targets = (Array.isArray(v) ? v : []).filter((x) => typeof x === "string");
      if (k.endsWith("*")) aliases.push([k.slice(0, -1), targets.filter((x) => x.endsWith("*")).map((x) => resolve(baseDir, x.slice(0, -1)))]);
      else aliases.push([k, targets.map((x) => resolve(baseDir, x)), true]);
    }
    aliases.sort((a, b) => b[0].length - a[0].length);
    if (t.baseUrl) aliases.push(["", [t.baseUrl]]); // bare specifiers under baseUrl
  } catch (err) {
    warn(`${rel(tsconfig)} could not be read (${err.message}); assuming "@/*" maps to ./ or ./src/`);
    fallback();
  }
}

// import x from "a" · import { a, type B } from "a" · import "a" · export * from "a" · export { a } from "a"
// · import("a") · require("a"); across lines, after other statements on the same line.
const IMPORT_RX = /(?:^|[;\n}])\s*(import|export)\s+(type\s+)?((?:(?!\b(?:import|export)\b)[\w*${},\s])*?)\s*from\s*['"]([^'"]+)['"]|(?:^|[;\n])\s*import\s*['"]([^'"]+)['"]|\b(?:import|require)\s*\(\s*['"`]([^'"`$]+)['"`]\s*\)/g;

// local names an import clause binds: [{ imported, local }], "*" for a namespace
function bindings(clause) {
  const out = [];
  const braces = clause.match(/\{([\s\S]*)\}/);
  const outside = clause.replace(/\{[\s\S]*\}/, "");
  const ns = outside.match(/\*\s*as\s+([\w$]+)/);
  if (ns) out.push({ imported: "*", local: ns[1], ns: true });
  else if (outside.includes("*")) out.push({ imported: "*", local: "*" });
  const def = outside.replace(/\*\s*as\s+[\w$]+/, "").match(/[\w$]+/);
  if (def) out.push({ imported: "default", local: def[0] });
  for (const part of braces ? braces[1].split(",") : []) {
    const m = part.trim().match(/^(type\s+)?([\w$]+)(?:\s+as\s+([\w$]+))?$/);
    if (m && !m[1]) out.push({ imported: m[2], local: m[3] ?? m[2] });
  }
  return out;
}

// exports of an admin module that reach the key: a Set of names, "*" when it cannot be narrowed
function keyExports(code) {
  const decls = [];
  for (const m of code.matchAll(/^(export\s+)?(?:async\s+)?(?:function\*?|const|let|var|class)\s+([\w$]+)/gm)) decls.push({ at: m.index, names: [m[2]], exported: m[1] ? m[2] : null });
  for (const m of code.matchAll(/^export\s+default\s+(?:async\s+)?(?:function\*?\s*|class\s+)?([\w$]+)?/gm)) decls.push({ at: m.index, names: [m[1] ?? "default"], exported: "default" });
  // const { SUPABASE_SECRET_KEY: key, URL } = process.env: binds key (the key's own binding only,
  // so a user client reading URL stays apart); a destructuring without the key binds all its names
  for (const m of code.matchAll(/^(?:export\s+)?(?:const|let|var)\s*\{([^{}]*)\}/gm)) {
    const parts = m[1].split(",").map((p) => p.trim().match(/^(?:\.\.\.)?([\w$]+)(?:\s*:\s*([\w$]+))?/)).filter(Boolean);
    const key = parts.filter((b) => /SERVICE_ROLE|SUPABASE_SECRET|serviceRole|supabaseSecret/.test(b[1]));
    const names = (key.length ? key : parts).map((b) => b[2] ?? b[1]);
    if (names.length) decls.push({ at: m.index, names, exported: null });
  }
  decls.sort((a, b) => a.at - b.at);
  decls.forEach((d, i) => { d.text = code.slice(d.at, decls[i + 1]?.at ?? code.length); d.hot = ADMIN_KEY.test(d.text); });
  for (let changed = true; changed; ) {
    changed = false;
    const hot = decls.filter((d) => d.hot).flatMap((d) => d.names).filter((n) => n !== "default").map(esc);
    if (!hot.length) break;
    const rx = new RegExp(`(?<![\\w$.])(?:${hot.join("|")})(?![\\w$])`);
    for (const d of decls) if (!d.hot && rx.test(d.text)) { d.hot = true; changed = true; }
  }
  const names = new Set(decls.filter((d) => d.hot && d.exported).map((d) => d.exported));
  const hotNames = new Set(decls.filter((d) => d.hot).flatMap((d) => d.names));
  for (const m of code.matchAll(/^export\s*\{([^}]*)\}(?!\s*from)/gm)) {
    for (const b of bindings(`{${m[1]}}`)) if (hotNames.has(b.imported)) names.add(b.local);
  }
  return names.size ? names : new Set(["*"]);
}

const cache = new Map();
function info(file) {
  if (cache.has(file)) return cache.get(file);
  let raw = "";
  try { raw = readFileSync(file, "utf8"); } catch { /* unreadable (broken symlink, deleted): empty */ }
  const { code, bare } = scan(raw, JSX_FILE.test(file));
  const lines = raw.split(/\r?\n/);
  const starts = [0];
  for (let i = 0; i < raw.length; i++) if (raw[i] === "\n") starts.push(i + 1);
  const lineAt = (offset) => {
    let lo = 0, hi = starts.length - 1;
    while (lo < hi) { const mid = (lo + hi + 1) >> 1; if (starts[mid] <= offset) lo = mid; else hi = mid - 1; }
    return lo + 1;
  };
  const head = code.trimStart();
  const imports = [];
  const importLines = new Set();
  for (const m of code.matchAll(IMPORT_RX)) {
    const spec = m[4] ?? m[5] ?? m[6];
    const at = m.index + m[0].search(/\b(import|export|require)\b/);
    if (bare[at] !== code[at]) continue; // written inside a string or template
    const line = lineAt(at);
    const endLine = lineAt(m.index + m[0].length - 1);
    // typeof import("x") is a type position, erased like import type
    let type = Boolean(m[2]) || (Boolean(m[6]) && /\btypeof\s*$/.test(code.slice(Math.max(0, at - 20), at)));
    const clause = m[3];
    if (!type && clause) {
      const inner = clause.match(/\{([\s\S]*)\}/);
      const outside = clause.replace(/\{[\s\S]*\}/, "").replace(/[,\s]/g, "");
      if (inner && !outside) {
        const parts = inner[1].split(",").map((s) => s.trim()).filter(Boolean);
        type = parts.length > 0 && parts.every((s) => s.startsWith("type "));
      }
    }
    const imp = { spec, line, type, kind: m[1] ?? "call", escaped: ESCAPE.test(lines.slice(Math.max(0, line - 2), endLine).join("\n")) };
    if (m[6]) {
      // const { a, b: c } = await import("x") / require("x")
      const d = code.slice(Math.max(0, at - 300), at).match(/(?:const|let|var)\s*\{([^{}]*)\}\s*=\s*(?:await\s+)?\(?\s*$/);
      imp.bindings = d ? d[1].split(",").map((p) => p.trim().match(/^([\w$]+)(?:\s*:\s*([\w$]+))?$/)).filter(Boolean).map((b) => ({ imported: b[1], local: b[2] ?? b[1] })) : null;
    } else imp.bindings = clause ? bindings(clause) : [];
    if (m[1] === "import") for (let l = line; l <= endLine; l++) importLines.add(l);
    imports.push(imp);
  }
  const r = rel(file);
  const buildsAdmin = ADMIN_KEY.test(code) && imports.some((x) => x.spec.startsWith("@supabase/")) && !envModules.includes(r);
  // a listed env module that is not *.public.* is the server one, whatever it imports
  const serverEnv = envModules.includes(r) && !PUBLIC_ENV.test(r);
  const guarded = imports.some((x) => x.spec === "server-only");
  const serverOnly = serverEnv || imports.some((x) => !x.type && serverSpec(file, x.spec)) || readsSecret(code, bare);
  const res = {
    lines, codeLines: code.split(/\r?\n/), bareLines: bare.split(/\r?\n/), bare, imports, importLines, buildsAdmin, serverOnly, serverEnv, guarded,
    client: /^['"]use client['"]/.test(head), server: /^['"]use server['"]/.test(head),
    adminOwn: buildsAdmin || adminModules.includes(r) ? keyExports(code) : null,
  };
  cache.set(file, res);
  return res;
}

const resolved = new Map();
function resolveSpec(from, spec) {
  const key = (spec.startsWith(".") ? dirname(from) : "") + "\0" + spec;
  if (resolved.has(key)) return resolved.get(key);
  const bases = [];
  let alias = null;
  if (spec.startsWith(".")) bases.push(resolve(dirname(from), spec));
  else {
    alias = aliases.find(([k, , exact]) => (exact ? spec === k : k && spec.startsWith(k))) ?? null;
    const a = alias ?? aliases.find(([k]) => k === "");
    if (a) for (const t of a[1]) bases.push(a[2] ? t : join(t, spec.slice(a[0].length)));
  }
  let hit = null;
  for (const p of bases) {
    const stem = p.replace(/\.(m|c)?jsx?$/, "");
    hit = [p, ...EXT.map((e) => stem + e), ...EXT.map((e) => join(p, "index" + e))].find(isFile) ?? null;
    if (hit) break;
  }
  if (!hit && !ASSET.test(spec) && (alias || /^[@~]\//.test(spec))) {
    warn(`${rel(from)}: "${spec}" ${alias ? `matches the alias "${alias[0]}${alias[2] ? "" : "*"}" but no file was found` : "looks like an alias, but tsconfig paths has none for it"}; the import is not followed`);
  }
  resolved.set(key, hit);
  return hit;
}

// first chain from a client file to a server-only module, or null. Results are kept per module:
// everything a clean walk visited is clean, every module on a found chain leaks.
const clean = new Set();
const leaky = new Map();
function leak(start) {
  if (clean.has(start)) return null;
  if (leaky.has(start)) return leaky.get(start);
  const seen = new Set([start]);
  const queue = [start];
  const parent = new Map();
  let found = null;
  search: for (let q = 0; q < queue.length; q++) {
    const file = queue[q];
    for (const imp of info(file).imports) {
      if (imp.type || imp.escaped) continue;
      if (serverSpec(file, imp.spec)) { found = [file, [`${rel(file)}:${imp.line} -> ${imp.spec}`]]; break search; }
      const target = resolveSpec(file, imp.spec);
      if (!target || seen.has(target) || clean.has(target)) continue;
      seen.add(target);
      const step = `${rel(file)}:${imp.line} -> ${rel(target)}`;
      const t = info(target);
      if (t.server) continue;
      if (t.serverOnly) { found = [file, [step]]; break search; }
      if (leaky.has(target)) { found = [file, [step, ...leaky.get(target)]]; break search; }
      parent.set(target, [file, step]);
      queue.push(target);
    }
  }
  if (!found) { for (const f of seen) clean.add(f); return null; }
  let [node, chain] = found;
  leaky.set(node, chain);
  while (parent.has(node)) {
    const [up, step] = parent.get(node);
    chain = [step, ...chain];
    leaky.set(up, chain);
    node = up;
  }
  return chain;
}

// names a module exports that are the admin client (own ones, or re-exported), or null
const adminMemo = new Map();
function adminExports(file) {
  if (adminMemo.has(file)) return adminMemo.get(file);
  adminMemo.set(file, null); // cycle guard
  const i = info(file);
  const names = new Set(i.adminOwn ?? []);
  for (const imp of i.imports) {
    if (imp.kind !== "export" || imp.type) continue;
    const target = resolveSpec(file, imp.spec);
    const a = target && adminExports(target);
    if (!a) continue;
    for (const b of imp.bindings) {
      if (b.imported === "*" && !b.ns) for (const n of a) names.add(n);
      else if (b.imported === "*" || a.has("*") || a.has(b.imported)) names.add(b.local);
    }
  }
  const res = names.size ? names : null;
  adminMemo.set(file, res);
  return res;
}

// lines of a file that use the admin client: [line number (1-based)]
function adminUses(file) {
  const i = info(file);
  const direct = [];
  const locals = [];
  for (const imp of i.imports) {
    if (imp.type || imp.kind === "export") continue;
    const target = resolveSpec(file, imp.spec);
    const a = target && adminExports(target);
    if (!a) continue;
    if (!imp.bindings) { direct.push(imp.line); continue; } // const m = await import(admin)
    for (const b of imp.bindings) {
      if (b.ns) locals.push(a.has("*") ? `${esc(b.local)}\\s*\\.` : `${esc(b.local)}\\s*\\.\\s*(?:${[...a].map(esc).join("|")})(?![\\w$])`);
      else if (a.has("*") || a.has(b.imported)) locals.push(`${esc(b.local)}(?![\\w$])`);
    }
  }
  if (locals.length) {
    const rx = new RegExp(`(?<![\\w$.])(?:${locals.join("|")})`);
    i.bareLines.forEach((l, n) => { if (!i.importLines.has(n + 1) && rx.test(l)) direct.push(n + 1); });
  }
  return [...new Set(direct)].sort((a, b) => a - b);
}

let scope;
const diffChains = new Map(); // diff mode: untouched client file -> its chain through a change
const noNew = new Set();
let diffFrom = null; // rule 4 compares against this: the merge base (diff mode) or HEAD (--file)
if (fileArgs.length) scope = fileArgs.filter((f) => EXT.some((e) => f.endsWith(e)) && isFile(f));
else if (all) scope = walk(root);
else {
  if (!gitRoot) stop("not a git repository; use --all or --file <path>");
  try {
    git("-C", root, "rev-parse", "--verify", "--quiet", `${base}^{commit}`);
  } catch {
    stop(`base ref '${base}' not found (CI needs fetch-depth: 0)`);
  }
  const g = (...a) => git("-C", root, "-c", "core.quotePath=false", ...a);
  try { diffFrom = g("merge-base", base, "HEAD"); } catch {
    stop(`no merge base between '${base}' and HEAD; a shallow clone has none (CI needs fetch-depth: 0)`);
  }
  const changed = new Set(
    [g("diff", "--name-only", `${base}...HEAD`), g("diff", "--name-only", "HEAD"), g("ls-files", "--others", "--exclude-standard", "--full-name")]
      .join("\n")
      .split("\n")
      .filter(Boolean),
  );
  const touched = (f) => changed.has(relative(gitRoot, f).split(sep).join("/"));
  // an untouched client file is in scope when it reaches a changed module that is server-only or
  // leaks, and is reported with that chain: an old leak in the same file does not hide a new one.
  // Only files that mention "use client" are scanned up front.
  const mentions = (f) => { try { return readFileSync(f, "utf8").includes("use client"); } catch { return false; } };
  scope = walk(root).filter((f) => {
    if (touched(f)) return true;
    if (!mentions(f) || !info(f).client) return false;
    const chain = newLeak(f, touched);
    if (chain) diffChains.set(f, chain);
    return Boolean(chain);
  });
}

// a chain from start through a changed module to a server-only one, or null. Walks like leak(),
// but stops at an unchanged server-only module (old debt); past the first changed module any
// leak counts. Modules that reach no such chain are kept in noNew.
function newLeak(start, touched) {
  if (noNew.has(start)) return null;
  const seen = new Set([start]);
  const queue = [[start, []]];
  for (let q = 0; q < queue.length; q++) {
    const [file, path] = queue[q];
    for (const imp of info(file).imports) {
      if (imp.type || imp.escaped || serverSpec(file, imp.spec)) continue; // file is unchanged: old debt
      const target = resolveSpec(file, imp.spec);
      if (!target || seen.has(target) || noNew.has(target)) continue;
      seen.add(target);
      const step = `${rel(file)}:${imp.line} -> ${rel(target)}`;
      const t = info(target);
      if (t.server) continue;
      if (touched(target)) {
        if (t.serverOnly) return [...path, step];
        const rest = leak(target);
        if (rest) return [...path, step, ...rest];
        continue;
      }
      if (t.serverOnly) continue;
      queue.push([target, [...path, step]]);
    }
  }
  for (const f of seen) noNew.add(f);
  return null;
}

// line numbers (1-based) added since diffFrom; null = every line counts (--all, untracked, no git)
function addedLines(file) {
  const from = diffFrom ?? (fileArgs.length && gitRoot ? "HEAD" : null);
  if (!from) return null;
  let out;
  try {
    const at = relative(gitRoot, file).split(sep).join("/");
    if (!git("-C", gitRoot, "ls-files", "--", at)) return null;
    out = git("-C", gitRoot, "diff", "-U0", "--no-color", "--no-ext-diff", "--no-textconv", from, "--", at);
  } catch { return null; }
  const set = new Set();
  for (const m of out.matchAll(/^@@ -\S+ \+(\d+)(?:,(\d+))? @@/gm)) {
    const start = Number(m[1]), count = m[2] === undefined ? 1 : Number(m[2]);
    for (let k = 0; k < count; k++) set.add(start + k);
  }
  return set;
}

const errors = [];
const escapedAt = (lines, n) => ESCAPE.test(lines[n] ?? "") || ESCAPE.test(lines[n - 1] ?? "");
for (const f of scope) {
  const r = rel(f);
  const i = info(f);
  if (i.client) {
    const chain = diffChains.get(f) ?? leak(f);
    if (chain) errors.push(`${r}: "use client" reaches a server-only module:\n    ${chain.join("\n    ")}\n  → pass the data in as props, or move the call into a Server Action / Route Handler`);
  }
  if (!ADMIN_PATHS.some((p) => p.test(r))) {
    for (const n of adminUses(f)) {
      if (!escapedAt(i.lines, n - 1)) errors.push(`${r}:${n}: admin client outside cron/webhook/script paths; it bypasses RLS → use the user's server client, or mark it \`// web-layers-ok: <why>\``);
    }
    if (adminModules.length && i.buildsAdmin && !adminModules.includes(r)) {
      const n = Math.max(0, i.codeLines.findIndex((l) => ADMIN_KEY.test(l)));
      if (!escapedAt(i.lines, n)) errors.push(`${r}:${n + 1}: builds a service-role client outside the admin module → import it from ${adminModules.join(" or ")}`);
    }
  }
  if (i.server) {
    const added = addedLines(f);
    const bl = i.bareLines;
    const rules = errorText(i.bare);
    bl.forEach((l, n) => {
      const last = valueEnd(bl, n);
      const span = bl.slice(n, last + 1), raw = i.lines.slice(n + 1, last + 1);
      const text = span.join(" ");
      if (added && !span.some((_, k) => added.has(n + k + 1))) return;
      const hit = rules.find(([rx]) => rx.test(text));
      if (!hit || LOG_CALL.test(text) || escapedAt(i.lines, n) || raw.some((x) => ESCAPE.test(x))) return;
      errors.push(`${r}:${n + 1}: a Server Action ${hit[1]}, or mark it \`// web-layers-ok: <why>\``);
    });
  }
  if (i.serverEnv && !i.guarded && !escapedAt(i.lines, 0)) {
    errors.push(`${r}:1: the server env module has no import "server-only"; without it a client import builds and ships the code that reads its secrets → add import "server-only" at the top`);
  }
  if (envModules.length && envModules.includes(r) && PUBLIC_ENV.test(r)) {
    i.bareLines.forEach((bl, n) => {
      if (!/\bprocess\.env\b/.test(bl) || escapedAt(i.lines, n)) return;
      const reads = [...i.codeLines[n].matchAll(/\bprocess\.env\b(?:\.([A-Za-z_$][\w$]*))?/g)];
      if (reads.some((m) => !m[1])) errors.push(`${r}:${n + 1}: non-literal process.env read in the public env module; Next inlines only literal process.env.NEXT_PUBLIC_X → write each name out`);
      for (const m of reads) {
        if (m[1] && !/^(NEXT_PUBLIC_\w+|NODE_ENV)$/.test(m[1])) errors.push(`${r}:${n + 1}: ${m[1]} in the public env module, which is bundled for the browser → only NEXT_PUBLIC_ names here; move it to the server env module`);
      }
    });
  } else if (envModules.length && !envModules.includes(r) && !envFree(r)) {
    const pub = envModules.find((m) => PUBLIC_ENV.test(m));
    const from = `${envModules.find((m) => m !== pub) ?? pub}${pub && pub !== envModules[0] ? ` (browser code: ${pub})` : ""}`;
    i.bareLines.forEach((l, n) => {
      if (escapedAt(i.lines, n)) return;
      for (const m of l.matchAll(/\bprocess\.env\b(?:\s*\.\s*([A-Za-z_$][\w$]*))?/g)) {
        if (m[1] && BUILD_ENV.test(m[1])) continue;
        errors.push(`${r}:${n + 1}: process.env${m[1] ? "." + m[1] : ""} outside ${envModules.join(", ")} → import the typed value from ${from}; only NODE_ENV, NEXT_RUNTIME and NEXT_PHASE are read directly, as literal process.env.NAME`);
      }
    });
  }
}

if (errors.length) {
  console.log(errors.join("\n"));
  console.log(`\n${ME}: ${errors.length} violation(s)`);
  process.exit(1);
}
console.log(`${ME}: ok (${scope.length} files)`);
