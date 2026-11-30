#!/usr/bin/env node
// skills@a6aeaf3 (managed by skills/sync.sh, edit it there)
// check_web_release.mjs: release gates a web app can check without the host or the database.
// It scans the whole app, not the diff: existing debt shows on every run until it is fixed.
//
// Usage:  node scripts/check_web_release.mjs [--env-example <file>] [--env-module <file>]...
//   --env-example <file>  the env example file (default: the first of .env.example, .env.local.example)
//   --env-module <file>   a typed env module whose schema keys count as reads; repeat it or
//                         separate with commas (default: lib/env.ts and lib/env.public.ts, also
//                         under src/, each when it exists; the option replaces the default)
// The app root is the nearest folder with package.json, searched upwards from the current
// directory (up to the git root). File options are relative to the current directory or the root.
// Exit:   0 clean, 1 violations, 2 cannot run (unknown option, an option's file is missing)
//
// Rules:
//   1. Every cron route (app/**/api/cron/**/route.*, also under src/, route groups dropped) has a
//      schedule in vercel.json, and every scheduled /api/cron path has a route. A route without a
//      schedule never runs; a schedule without a route fails every night. A dynamic segment
//      (api/cron/[job]) matches every schedule of that shape and needs at least one.
//   2. A cron route compares the authorization header with CRON_SECRET: the header read and the
//      secret read sit in the route file, or in a helper module the route imports and uses
//      (helpers of helpers are followed, through relative paths and the tsconfig paths aliases).
//      Comments and an env schema that only lists the name do not count.
//   3. Every env name the code reads is listed in the env example file. Reads: process.env.X,
//      process.env["X"], const { X } = process.env, and the keys of the env modules (the Zod
//      schema). Scanned: every code file under the app root, except tests, tool configs,
//      scripts/, supabase/ and build output. Names the platform sets itself (VERCEL_*,
//      NEXT_PUBLIC_VERCEL_*, NODE_ENV, TZ, CI ...) are not required. A dynamic read
//      (process.env[`X_${id}`]) is printed as a warning: list its names by hand.
import { execFileSync } from "node:child_process";
import { existsSync, readFileSync, readdirSync, realpathSync, statSync } from "node:fs";
import { dirname, isAbsolute, join, relative, resolve, sep } from "node:path";

const ME = "check_web_release";
const stop = (msg) => { console.error(`${ME}: ${msg}`); process.exit(2); };
const flags = { "--env-example": [], "--env-module": [] };
for (let argv = process.argv.slice(2), i = 0; i < argv.length; i++) {
  let a = argv[i], v;
  const eq = a.startsWith("--") ? a.indexOf("=") : -1;
  if (eq !== -1) { v = a.slice(eq + 1); a = a.slice(0, eq); }
  if (!(a in flags)) stop(`unknown option ${a}`);
  v ??= argv[++i];
  if (!v || v.startsWith("--")) stop(`${a} needs a value`);
  flags[a].push(v);
}

const isFile = (p) => { try { return statSync(p).isFile(); } catch { return false; } };
let cwd = process.cwd();
try { cwd = realpathSync(cwd); } catch { /* keep */ }
let gitRoot = null;
try { gitRoot = resolve(execFileSync("git", ["rev-parse", "--show-toplevel"], { encoding: "utf8", stdio: ["ignore", "pipe", "ignore"] }).trim()); } catch { /* not a git repo */ }
const samePath = (a, b) => (process.platform === "win32" ? a.toLowerCase() === b.toLowerCase() : a === b);
let root = cwd;
while (!existsSync(join(root, "package.json"))) {
  const up = dirname(root);
  if ((gitRoot && samePath(root, gitRoot)) || up === root) { root = cwd; break; }
  root = up;
}
const rel = (p) => relative(root, p).split(sep).join("/");
// an option's file: relative to the current directory, else to the app root
const optFile = (name, p) => [resolve(cwd, p), resolve(root, p)].find(isFile) ?? stop(`${name} ${p}: file not found`);
const errors = [];
const warnings = [];
const warn = (msg) => { if (!warnings.includes(msg)) warnings.push(msg); };
const CODE = /\.(ts|tsx|mts|cts|js|jsx|mjs|cjs)$/;
const EXT = [".ts", ".tsx", ".js", ".jsx", ".mjs", ".mts"];
// folders skipped anywhere, and folders skipped at the app root or under src/ only (a route
// may be called app/test/)
const SKIP_ANY = new Set(["node_modules", "__tests__", "__mocks__", "__fixtures__"]);
const SKIP_TOP = new Set(["dist", "build", "out", "coverage", "scripts", "supabase", "public", "tests", "test", "e2e", "fixtures", "playwright", "cypress"]);
const TOOL_FILE = /\.(test|spec)\.|\.d\.[cm]?ts$|^(vitest|vite|jest|playwright|cypress|eslint|prettier|postcss|tailwind|commitlint|lint-staged|knip)\.config\.|\.setup\.[cm]?[jt]sx?$/;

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

const sources = new Map();
function source(file) {
  if (!sources.has(file)) {
    let raw = "";
    try { raw = readFileSync(file, "utf8"); } catch { /* unreadable: empty */ }
    sources.set(file, scan(raw, JSX_FILE.test(file)));
  }
  return sources.get(file);
}

// code files under dir; a broken symlink is skipped, a symlinked folder is not entered
function walk(dir, out = [], top = true) {
  let entries = [];
  try { entries = readdirSync(dir, { withFileTypes: true }); } catch { return out; }
  for (const e of entries) {
    if (e.name.startsWith(".") || SKIP_ANY.has(e.name) || (top && SKIP_TOP.has(e.name))) continue;
    const p = join(dir, e.name);
    if (e.isDirectory()) { walk(p, out, top && e.name === "src"); continue; }
    if (!CODE.test(e.name) || TOOL_FILE.test(e.name)) continue;
    if (e.isFile() || (e.isSymbolicLink() && isFile(p))) out.push(p);
  }
  return out;
}
const files = walk(root);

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
  const noComments = pass(text.replace(/^\uFEFF/, ""), (s, i) => {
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
// (the same loader as check_web_layers.mjs; the scripts are synced as standalone files)
let aliases = [];
const tsconfig = ["tsconfig.json", "jsconfig.json"].map((f) => join(root, f)).find(isFile);
const fallback = () => { aliases = [["@/", [root, join(root, "src")]], ["~/", [root, join(root, "src")]]]; };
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
    warn(`${rel(tsconfig)} could not be read (${err.message}); assuming "@/*" and "~/*" map to ./ or ./src/`);
    fallback();
  }
}

function resolveImport(from, spec) {
  const bases = [];
  if (spec.startsWith(".")) bases.push(resolve(dirname(from), spec));
  else {
    const a = aliases.find(([k, , exact]) => (exact ? spec === k : k && spec.startsWith(k))) ?? aliases.find(([k]) => k === "");
    if (a) for (const t of a[1]) bases.push(a[2] ? t : join(t, spec.slice(a[0].length)));
    // no alias in tsconfig paths for it: the usual app-root meaning of @/ and ~/
    else if (/^[@~]\//.test(spec)) bases.push(join(root, spec.slice(2)), join(root, "src", spec.slice(2)));
  }
  for (const p of bases) {
    const stem = p.replace(/\.(m|c)?jsx?$/, "");
    const hit = [p, ...EXT.map((e) => stem + e), ...EXT.map((e) => join(p, "index" + e))].find(isFile);
    if (hit) return hit;
  }
  return null;
}

// does this module compare the authorization header with CRON_SECRET, itself or in a helper it uses?
const SECRET_READ = /(?:\.|\[\s*["'`])CRON_SECRET\b|\{[^{}]*\bCRON_SECRET\b[^{}]*\}\s*=/;
const HEADER_READ = /["'`]authorization["'`]/i;
function checksCron(file, depth = 0, seen = new Set()) {
  if (seen.has(file)) return false;
  seen.add(file);
  const { code, bare } = source(file);
  if (SECRET_READ.test(code) && HEADER_READ.test(code)) return true;
  if (depth >= 3) return false;
  for (const m of code.matchAll(/(?:^|[;\n}])\s*import\s+((?:(?!\bimport\b)[\w*${},\s])*?)\s*from\s*['"]([^'"]+)['"]/g)) {
    if (/^type\b/.test(m[1].trim())) continue;
    const target = resolveImport(file, m[2]);
    if (!target) continue;
    const names = [...m[1].replace(/\b[\w$]+\s+as\s+/g, "").matchAll(/[\w$]+/g)].map((x) => x[0]).filter((x) => x !== "type");
    // used outside the import statement itself
    const rest = bare.slice(0, m.index) + bare.slice(m.index + m[0].length);
    if (names.some((n) => new RegExp(`(?<![\\w$.])${n.replace(/\$/g, "\\$")}(?![\\w$])`).test(rest)) && checksCron(target, depth + 1, seen)) return true;
  }
  return false;
}

// 1 + 2: crons
const routes = new Map();
for (const f of files) {
  const r = rel(f);
  if (!/^(src\/)?app\/(.*\/)?route\.(ts|tsx|js|jsx|mjs)$/.test(r)) continue;
  const path = "/" + dirname(r).replace(/^(src\/)?app\/?/, "").split("/").filter((s) => !/^\(.*\)$/.test(s) && !s.startsWith("@")).join("/");
  if (path.startsWith("/api/cron/")) routes.set(path, f);
}
// "/api/cron/[job]" as a pattern for scheduled paths; null for a static route
const segment = (s) => (/^\[\[\.\.\..+\]\]$/.test(s) ? "(?:/.+)?" : /^\[\.\.\..+\]$/.test(s) ? "/.+" : /^\[.+\]$/.test(s) ? "/[^/]+" : "/" + s.replace(/[.*+?^${}()|[\]\\]/g, "\\$&"));
const dynamic = (path) => (path.includes("[") ? new RegExp("^" + path.split("/").slice(1).map(segment).join("") + "$") : null);
let scheduled = [];
const vj = join(root, "vercel.json");
if (existsSync(vj)) {
  try {
    const crons = JSON.parse(readFileSync(vj, "utf8").replace(/^﻿/, "")).crons ?? [];
    if (!Array.isArray(crons)) throw new Error('"crons" is not a list');
    scheduled = crons.filter((c) => typeof c?.path === "string").map((c) => c.path.split("?")[0].replace(/\/$/, ""));
  } catch (e) { errors.push(`vercel.json: not valid (${e.message}) → no cron schedule can be read from it`); }
}
const matched = new Set();
for (const [path, f] of routes) {
  const rx = dynamic(path);
  const hits = scheduled.filter((p) => (rx ? rx.test(p) : p === path));
  hits.forEach((p) => matched.add(p));
  if (!hits.length) {
    errors.push(rx
      ? `${rel(f)}: dynamic cron route that no schedule in vercel.json matches → add one entry per job, with the real path in place of the [segment]`
      : `${rel(f)}: cron route without a schedule in vercel.json → add { "path": "${path}", "schedule": "..." }`);
  }
  if (!checksCron(f)) errors.push(`${rel(f)}: cron route does not compare the authorization header with CRON_SECRET (in the route or a helper it calls) → Bearer check with timingSafeEqual, 500 when unset`);
}
for (const p of scheduled) if (p.startsWith("/api/cron/") && !matched.has(p)) errors.push(`vercel.json: schedules ${p}, but there is no route for it`);

// 3: env names vs the example file
const exArg = flags["--env-example"].at(-1);
const exPath = exArg ? optFile("--env-example", exArg) : [".env.example", ".env.local.example"].map((f) => join(root, f)).find(isFile);
// the typed env modules: the ones named, else the two conventional files where they exist
const namedModules = flags["--env-module"].flatMap((v) => v.split(",")).map((s) => s.trim()).filter(Boolean).map((p) => optFile("--env-module", p));
const envModules = namedModules.length ? namedModules : ["lib/env.ts", "lib/env.public.ts", "src/lib/env.ts", "src/lib/env.public.ts"].map((p) => join(root, p)).filter(isFile);
// names the platform sets itself: Vercel system and framework variables, the function runtime's
// reserved names, and what Node and Next set
const PLATFORM = /^((NEXT_PUBLIC_)?VERCEL(_|$)|AWS_LAMBDA_|__NEXT_)/;
const PLATFORM_NAMES = new Set(["NODE_ENV", "NEXT_RUNTIME", "NEXT_PHASE", "PORT", "CI", "TZ", "NOW_REGION", "AWS_EXECUTION_ENV", "LAMBDA_TASK_ROOT", "LAMBDA_RUNTIME_DIR", "PATH", "HOME", "TEMP"]);
let exFile = null;
if (!exPath) {
  errors.push(`no env example file (.env.example) → list every env name the app reads, with empty values`);
} else {
  exFile = rel(exPath);
  const listed = new Set(readFileSync(exPath, "utf8").split(/\r?\n/).map((l) => l.match(/^\s*(?:export\s+)?([A-Z_][A-Z0-9_]*)\s*=/)?.[1]).filter(Boolean));
  const read = new Map();
  const add = (name, at) => { if (!read.has(name)) read.set(name, at); };
  for (const f of files) {
    const { code, bare } = source(f);
    const lineOf = (i) => code.slice(0, i).split("\n").length;
    const live = (m) => bare[m.index] === code[m.index]; // not inside a string
    for (const m of code.matchAll(/process\.env(?:\.([A-Z_][A-Z0-9_]*)|\[\s*["']([A-Z_][A-Z0-9_]*)["']\s*\])/g)) if (live(m)) add(m[1] ?? m[2], `${rel(f)}:${lineOf(m.index)}`);
    for (const m of code.matchAll(/\{([^{}]*)\}\s*=\s*process\.env\b/g)) {
      if (!live(m)) continue;
      for (const part of m[1].split(",")) { const n = part.trim().match(/^([A-Z_][A-Z0-9_]*)/)?.[1]; if (n) add(n, `${rel(f)}:${lineOf(m.index)}`); }
    }
    for (const m of code.matchAll(/process\.env\[\s*`([^`]*\$\{[^`]*)`\s*\]/g)) if (live(m)) warnings.push(`${rel(f)}:${lineOf(m.index)}: dynamic env read \`${m[1]}\`; list its names in ${exFile} by hand`);
  }
  for (const mod of envModules) {
    const { code } = source(mod);
    for (const m of code.matchAll(/(?:^|[{,])[ \t]*([A-Z_][A-Z0-9_]*)\s*:/gm)) add(m[1], `${rel(mod)}:${code.slice(0, m.index).split("\n").length}`);
  }
  for (const [name, at] of read) {
    if (!listed.has(name) && !PLATFORM.test(name) && !PLATFORM_NAMES.has(name)) errors.push(`${at}: reads ${name}, which ${exFile} does not list → add \`${name}=\` there and set it in every deploy environment`);
  }
}

if (warnings.length) console.log(warnings.map((w) => `warning: ${w}`).join("\n"));
if (errors.length) {
  console.log(errors.join("\n"));
  console.log(`\n${ME}: ${errors.length} violation(s)`);
  process.exit(1);
}
console.log(`${ME}: ok (${routes.size} cron routes, env example ${exFile})`);
