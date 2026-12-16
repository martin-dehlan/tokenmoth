#!/usr/bin/env node
// skills@b3cdd01 (managed by skills/sync.sh, edit it there)
// check_web_release.mjs: release gates a web app can check without the host or the database.
// It scans the whole app, not the diff: existing debt shows on every run until it is fixed.
//
// Usage:  node scripts/check_web_release.mjs [--env-example <file>] [--env-module <file>]...
//         node scripts/check_web_release.mjs --client-env   (the "prebuild" step: no secret in a client env var)
//   --env-example <file>  the env example file (default: the first of .env.example, .env.local.example)
//   --env-module <file>   a typed env module whose schema keys count as reads; repeat it or
//                         separate with commas (default: lib/env.ts and lib/env.public.ts, also
//                         under src/, each when it exists; the option replaces the default)
// The app root is the nearest folder with package.json, searched upwards from the current
// directory (up to the git root). File options are relative to the current directory or the root.
// Exit:   0 clean, 1 violations, 2 cannot run (unknown option, an option's file is missing)
//
// Rules:
//   1. Every path vercel.json schedules has a route (app/**/route.*, also under src/, route groups
//      dropped; pages/api/** too), whatever its folder, and every route under api/cron (the bare
//      /api/cron too) has a schedule. A route without a schedule never runs; a schedule without a
//      route fails every night. A dynamic segment (api/cron/[job]) matches every schedule of that
//      shape and needs at least one. In a typed config (vercel.ts, .mts, .js, .mjs, .cjs) every
//      literal "path" value is a schedule; a route without one there is a warning only, and so is
//      a typed config with no literal path.
//   2. A cron route (scheduled, or under api/cron) compares the authorization header with
//      CRON_SECRET: the header read and the secret read sit in the route file, or in a helper
//      module the route imports and uses (helpers of helpers are followed, through relative paths,
//      the tsconfig paths aliases and barrels, for the names the route uses: named imports, the
//      members of a namespace import, `export *` only into a module that exports one of them;
//      `export * as x` is not followed).
//      Comments and an env schema that only lists the name do not count.
//   3. Every env name the code reads is listed in the env example file. Reads: process.env.X,
//      process.env?.X, process.env["X"] or [`X`], const { X } = process.env, and the keys of the env
//      modules (the Zod schema). Scanned: every code file under the app root, except tests, tool
//      configs (hardhat too), scripts/, supabase/, a root contracts/ and build output. Names the
//      platform sets itself (VERCEL_*, NEXT_PUBLIC_VERCEL_*, NODE_ENV, TZ, CI ...) are not
//      required. A dynamic read (process.env[`X_${id}`]) is printed as a warning: list its names by hand.
//      And the other way: every name the example lists is used by some code file of the app
//      (any folder, scripts/, supabase/, tests and tool configs included, comments not), or it is
//      name drift (`PINATA_JWT_SECRET` listed, `PINATA_JWT` read): rename one side; a name only an
//      SDK reads (`BLOB_READ_WRITE_TOKEN`) goes into the env module schema. With a dynamic
//      read in the app this is a warning only. `.env.local.example` still counts as the example,
//      with a warning: the standard name is `.env.example`.
//   4. An app deployed with the Vercel CLI (vercel.json or a typed config, .vercel/project.json, or VERCEL_TOKEN in
//      .env.tools.example) has a .vercelignore that ignores .env and every .env.* file except the
//      examples: the usual names and every such file at the app root. The CLI uploads the working tree and
//      reads only that file, not .gitignore. In a monorepo the file that counts sits in the folder
//      the project deploys (its Root Directory): run the check from there.
//      With a Playwright config at any depth it also ignores what a run leaves behind with session
//      cookies in it: e2e/.auth, test-results and playwright-report next to each config (and in the
//      folder of its package.json), and the whole folder (not just the named file) of every storageState path that is a literal in
//      the config, a *.setup.ts or a global-setup.ts (a const or a path.join of literals too). A
//      path the check cannot read (built by a helper, a state written by other code) is a warning:
//      check its folder by hand.
//   5. package.json has a "prebuild" (or "build") script that runs the client env check
//      (check_web_release.mjs --client-env, or check_env.py --process-env): `npm run build` then
//      stops before a secret in a NEXT_PUBLIC_ value from the host is inlined into the client.
import { execFileSync } from "node:child_process";
import { existsSync, readFileSync, readdirSync, realpathSync, statSync } from "node:fs";
import { dirname, isAbsolute, join, relative, resolve, sep } from "node:path";

const ME = "check_web_release";
const stop = (msg) => { console.error(`${ME}: ${msg}`); process.exit(2); };
// --client-env: only the build's own environment, for "prebuild" (node is in every Next build;
// python3 is not). Same shapes as git-workflow's check_env.py, rule 1 with --process-env.
if (process.argv.includes("--client-env")) {
  if (process.argv.length > 3) stop("--client-env takes no other option");
  const SHAPES = [
    ["a secret API key (sk_)", /(?<![A-Za-z0-9_-])sk_(live|test)_[A-Za-z0-9]{10,}|(?<![A-Za-z0-9_-])sk_[A-Za-z0-9]{20,}/],
    ["an AI provider key (sk-)", /(?<![A-Za-z0-9_-])sk-(ant-|proj-)?(?=[A-Za-z0-9_-]*[0-9])[A-Za-z0-9_-]{20,}/],
    ["a restricted API key (rk_)", /(?<![A-Za-z0-9_-])rk_(live|test)_[A-Za-z0-9]{10,}/],
    ["a webhook secret (whsec_)", /(?<![A-Za-z0-9_-])whsec_[A-Za-z0-9+/=]{16,}/],
    ["a Supabase secret key (sb_secret_)", /(?<![A-Za-z0-9_-])sb_secret_[A-Za-z0-9_-]{8,}/],
    ["a private key (PEM)", /-----BEGIN [A-Z ]*PRIVATE KEY-----/],
  ];
  const kind = (v) => {
    for (const [k, rx] of SHAPES) if (rx.test(v)) return k;
    for (const m of v.matchAll(/eyJ[A-Za-z0-9_-]{8,}\.(eyJ[A-Za-z0-9_-]{8,})\.[A-Za-z0-9_-]{8,}/g)) {
      try { if (JSON.parse(Buffer.from(m[1], "base64url").toString()).role === "service_role") return "a service_role JWT"; } catch { /* not JSON */ }
    }
    return null;
  };
  const found = Object.keys(process.env).sort().filter((k) => /^(NEXT_PUBLIC_|VITE_|EXPO_PUBLIC_|PUBLIC_)/.test(k))
    .map((k) => [k, kind(process.env[k])]).filter(([, k]) => k);
  for (const [k, what] of found) console.error(`${ME}: environment: ${k} holds ${what}, and the build inlines it into the client → set the secret under a server-only name in the host and rotate it`);
  if (found.length) process.exit(1);
  console.log(`${ME}: client env ok`);
  process.exit(0);
}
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
// at the app root only: a Hardhat or Foundry project, whose deploy key is a tool value (.env.tools);
// src/contracts/ may be app code that reads contract addresses
const SKIP_ROOT = new Set(["contracts"]);
// tool config; check_web_layers.mjs has the same list plus next.config (keep the two equal)
const TOOL_FILE = /\.(test|spec)\.|\.d\.[cm]?ts$|^(vitest|vite|jest|playwright|cypress|eslint|prettier|postcss|tailwind|commitlint|lint-staged|knip|drizzle|open-next|hardhat)\.config\.|\.setup\.[cm]?[jt]sx?$/;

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
    if (e.name.startsWith(".") || SKIP_ANY.has(e.name) || (top && SKIP_TOP.has(e.name)) || (dir === root && SKIP_ROOT.has(e.name))) continue;
    const p = join(dir, e.name);
    if (e.isDirectory()) { walk(p, out, top && e.name === "src"); continue; }
    if (!CODE.test(e.name) || TOOL_FILE.test(e.name)) continue;
    if (e.isFile() || (e.isSymbolicLink() && isFile(p))) out.push(p);
  }
  return out;
}
const files = walk(root);
const readText = (p) => { try { return readFileSync(p, "utf8").replace(/^\uFEFF/, ""); } catch { return null; } };
// every file of the app that can use an env name, for the names the env example lists: code,
// tools, tests, shell and Python scripts, configs (wrangler, supabase/config.toml), CI workflows
const USES = /\.(sh|bash|py|toml|json|jsonc|ya?ml|dart)$/;
function walkAll(dir, out = []) {
  let entries = [];
  try { entries = readdirSync(dir, { withFileTypes: true }); } catch { return out; }
  for (const e of entries) {
    if ((e.name.startsWith(".") && !(dir === root && e.name === ".github")) || e.name === "node_modules" || ["dist", "build", "out", "coverage"].includes(e.name)) continue;
    const p = join(dir, e.name);
    if (e.isDirectory()) { walkAll(p, out); continue; }
    if ((CODE.test(e.name) || USES.test(e.name)) && !/^package-lock\.json$/.test(e.name) && (e.isFile() || (e.isSymbolicLink() && isFile(p)))) out.push(p);
  }
  return out;
}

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

const SECRET_READ = /(?:\.|\[\s*["'`])CRON_SECRET\b|\{[^{}]*\bCRON_SECRET\b[^{}]*\}\s*=/;
// headers.get("authorization") in a route handler, req.headers.authorization in pages/api
const HEADER_READ = /["'`]authorization["'`]|\.headers\??\.authorization\b/i;
const esc = (n) => n.replace(/\$/g, "\\$");
const ESM = /(?:^|[;\n}])\s*export\b/;
// a name the module declares itself (export const/function/class/namespace/enum, default, a
// destructured const)
const declaresOwn = (code, n) => (n === "default" ? /\bexport\s+default\b/ : new RegExp(`\\bexport\\s+(?:declare\\s+)?(?:abstract\\s+)?(?:async\\s+)?(?:const|let|var|function\\s*\\*?|class|namespace|enum)\\s+${esc(n)}(?![\\w$])|\\bexport\\s+(?:const|let|var)\\s*\\{[^{}]*(?<![\\w$])${esc(n)}(?![\\w$])`)).test(code);
// export { a, b as c } without "from": exported name → local name
function localExports(code) {
  const out = new Map();
  for (const m of code.matchAll(/\bexport\s*\{([^{}]*)\}(?!\s*from\b)/g)) {
    for (const part of m[1].split(",")) {
      const p = part.trim();
      if (!p || /^type\s/.test(p)) continue;
      const [local, exported = local] = p.split(/\s+as\s+/);
      out.set(exported, local);
    }
  }
  return out;
}
// the names a CommonJS module exports: exports.X =, module.exports.X =, module.exports = { X }
function cjsNames(code) {
  const out = new Set([...code.matchAll(/\b(?:module\.)?exports\.([\w$]+)\s*=/g)].map((m) => m[1]));
  for (const part of code.match(/\bmodule\.exports\s*=\s*\{([^{}]*)\}/)?.[1].split(",") ?? []) {
    const n = part.trim().match(/^(?:async\s+)?([\w$]+)/)?.[1];
    if (n) out.add(n);
  }
  return out;
}
// does this module compare the authorization header with CRON_SECRET, itself or in a helper it uses?
// `wanted`: the names the importer uses (null: the whole module). `via`: how it was reached; a
// module behind `export *` counts only when it exports a wanted name (a CommonJS one by its
// exports.X names), so a barrel that re-exports both db and verifyCron passes a route only when
// the route uses verifyCron. `follow` false: the importer uses a namespace as a value (fn(lib),
// lib[x]), so which re-export it reaches is unknown and none is followed (fail closed).
function checksCron(file, depth = 0, seen = new Set(), wanted = null, via = "import", follow = true) {
  const key = `${file}\0${wanted?.join(",") ?? "*"}\0${via}\0${follow}`;
  if (seen.has(key)) return false;
  seen.add(key);
  const { code, bare } = source(file);
  const esm = ESM.test(code);
  const locals = localExports(code);
  const own = wanted ? wanted.filter((n) => declaresOwn(code, n)) : [];
  const passed = wanted ? wanted.filter((n) => locals.has(n)) : [];
  let used = true;
  if (wanted && via === "star") used = esm ? own.length + passed.length > 0 : wanted.some((n) => cjsNames(code).has(n));
  if (used && SECRET_READ.test(code) && HEADER_READ.test(code)) return true;
  if (depth >= 3) return false;
  if (used) {
    // a barrel of imports (import { verifyCron } ...; export { verifyCron, db }): only the imports
    // of the wanted names
    const only = wanted && esm && !own.length && passed.length ? new Set(passed.map((n) => locals.get(n))) : null;
    const reexported = new Set(locals.values());
    for (const m of code.matchAll(/(?:^|[;\n}])\s*import\s+((?:(?!\bimport\b)[\w*${},\s])*?)\s*from\s*['"]([^'"]+)['"]/g)) {
      const clause = m[1].trim();
      if (/^type\b/.test(clause)) continue;
      const target = resolveImport(file, m[2]);
      if (!target) continue;
      // [the name the target exports, the local name]
      const pairs = [];
      const def = clause.match(/^([\w$]+)\s*(?:,|$)/);
      if (def) pairs.push(["default", def[1]]);
      for (const part of clause.match(/\{([^{}]*)\}/)?.[1].split(",") ?? []) {
        const p = part.trim();
        if (!p || /^type\s/.test(p)) continue;
        const [orig, local = orig] = p.split(/\s+as\s+/);
        pairs.push([orig, local]);
      }
      // used outside the import statement itself
      const rest = bare.slice(0, m.index) + bare.slice(m.index + m[0].length);
      const uses = (local) => new RegExp(`(?<![\\w$.])${esc(local)}(?![\\w$])`).test(rest);
      const ns = clause.match(/\*\s*as\s+([\w$]+)/)?.[1];
      if (ns && (!only || only.has(ns))) {
        // import * as lib: the members it reads are the names; used as a value, unknown
        const all = rest.match(new RegExp(`(?<![\\w$.])${esc(ns)}(?![\\w$])`, "g"))?.length ?? 0;
        // a type position (typeof lib.verifyCron) calls nothing: it counts as an unknown use
        const members = [...rest.matchAll(new RegExp(`(?<![\\w$.])(?<!\\btypeof\\s+)${esc(ns)}\\s*\\??\\.\\s*([\\w$]+)`, "g"))].map((x) => x[1]);
        if (all > members.length && checksCron(target, depth + 1, seen, null, "import", false)) return true;
        if (all === members.length && members.length && checksCron(target, depth + 1, seen, [...new Set(members)])) return true;
      }
      // reached as a namespace value: an import it only passes on is unknown too (fail closed)
      const hit = pairs.filter(([, local]) => (!only || only.has(local)) && (follow || !reexported.has(local)) && uses(local));
      if (hit.length && checksCron(target, depth + 1, seen, hit.map(([o]) => o))) return true;
    }
  }
  if (!follow) return false;
  // a barrel (lib/cron/index.ts: export { verifyCron } from "./auth"): follow a re-export only for
  // a name the importer uses; export * passes the names on, the module behind it must export one
  const REEXP = /(?:^|[;\n}])\s*export\s+(?!type\b)(?:\*(?:\s+as\s+([\w$]+))?|\{([^{}]*)\})\s*from\s*['"]([^'"]+)['"]/g;
  const named = new Set();
  for (const m of code.matchAll(REEXP)) {
    if (m[1]) named.add(m[1]);
    for (const p of m[2]?.split(",") ?? []) { const t = p.trim(); if (t && !/^type\s/.test(t)) named.add(t.split(/\s+as\s+/).pop()); }
  }
  for (const m of code.matchAll(REEXP)) {
    const target = resolveImport(file, m[3]);
    if (!target) continue;
    let next = wanted, how = "star";
    if (m[2] !== undefined) {
      const pairs = m[2].split(",").map((p) => p.trim()).filter((p) => p && !/^type\s/.test(p)).map((p) => { const [o, e = o] = p.split(/\s+as\s+/); return [o, e]; });
      const sel = wanted ? pairs.filter(([, e]) => wanted.includes(e)) : pairs;
      if (!sel.length) continue;
      next = sel.map(([o]) => o); how = "import";
    } else if (m[1]) {
      // export * as cron: which members the importer reads is not tracked; not followed (fail closed)
      continue;
    } else if (wanted) {
      // export * reaches neither default nor a name this module declares or exports itself
      next = wanted.filter((n) => n !== "default" && !own.includes(n) && !passed.includes(n) && !named.has(n));
      if (!next.length) continue;
    }
    if (checksCron(target, depth + 1, seen, next, how)) return true;
  }
  return false;
}

// 1 + 2: crons. Every route of the app by its URL path: a schedule may point anywhere.
const allRoutes = new Map();
for (const f of files) {
  const r = rel(f);
  let path;
  if (/^(src\/)?app\/(.*\/)?route\.(ts|tsx|js|jsx|mjs)$/.test(r)) path = dirname(r).replace(/^(src\/)?app\/?/, "");
  else if (/^(src\/)?pages\/api\/.*\.(ts|tsx|js|jsx|mjs)$/.test(r)) path = r.replace(/^(src\/)?pages\//, "").replace(/\.\w+$/, "").replace(/(^|\/)index$/, "");
  else continue;
  path = "/" + path.split("/").filter((s) => s && !/^\(.*\)$/.test(s) && !s.startsWith("@")).join("/");
  if (!allRoutes.has(path)) allRoutes.set(path, f);
}
const cronFolder = (path) => path === "/api/cron" || path.startsWith("/api/cron/");
// "/api/cron/[job]" as a pattern for scheduled paths; null for a static route
const segment = (s) => (/^\[\[\.\.\..+\]\]$/.test(s) ? "(?:/.+)?" : /^\[\.\.\..+\]$/.test(s) ? "/.+" : /^\[.+\]$/.test(s) ? "/[^/]+" : "/" + s.replace(/[.*+?^${}()|[\]\\]/g, "\\$&"));
const dynamic = (path) => (path.includes("[") ? new RegExp("^" + path.split("/").slice(1).map(segment).join("") + "$") : null);
// the route a scheduled path reaches, as Next picks it: static, then [segment], then catch-all
const rank = (path) => (path.match(/\[\.\.\./g) ?? []).length * 100 + (path.match(/\[/g) ?? []).length;
const rxOf = new Map([...allRoutes.keys()].map((p) => [p, dynamic(p)]));
const reached = new Map();
const routeOf = (p) => { if (!reached.has(p)) reached.set(p, allRoutes.get(p) ?? [...allRoutes].filter(([path]) => rxOf.get(path)?.test(p)).sort(([a], [b]) => rank(a) - rank(b))[0]?.[1]); return reached.get(p); };
let scheduled = [];
const vj = join(root, "vercel.json");
let vjCrons = false;
if (existsSync(vj)) {
  try {
    const json = JSON.parse(readFileSync(vj, "utf8").replace(/^﻿/, ""));
    vjCrons = json.crons !== undefined;
    const crons = json.crons ?? [];
    if (!Array.isArray(crons)) throw new Error('"crons" is not a list');
    scheduled = crons.filter((c) => typeof c?.path === "string").map((c) => c.path.split("?")[0].replace(/\/$/, ""));
  } catch (e) { errors.push(`vercel.json: not valid (${e.message}) → no cron schedule can be read from it`); }
}
// the typed config: the names Vercel reads (https://vercel.com/docs/project-configuration/vercel-ts,
// "You can also use vercel.js, vercel.mjs, vercel.cjs, or vercel.mts"). It is code, so only the
// literal "path" strings of its crons array are read: every one of them must reach a route that
// checks CRON_SECRET, but a route without a schedule there is not reported (a computed entry hides).
const typedConfig = ["vercel.ts", "vercel.mts", "vercel.js", "vercel.mjs", "vercel.cjs"].find((f) => isFile(join(root, f)));
const fromTyped = typedConfig && !vjCrons;
const cronFile = fromTyped ? typedConfig : "vercel.json";
if (fromTyped) {
  // every literal "path" value of the file (crons may sit in a const: const crons = [...]);
  // quoted keys too, as pasted from vercel.json
  const { code } = source(join(root, typedConfig));
  const before = scheduled.length;
  for (const m of code.matchAll(/(?<![\w$])(["']?)path\1\s*:\s*(["'`])(\/[^"'`$\n]*)\2/g)) scheduled.push(m[3].split("?")[0].replace(/\/$/, ""));
  if (scheduled.length === before) warn(`no literal cron path read from ${typedConfig}: a scheduled route outside api/cron is not checked for CRON_SECRET, and a route under api/cron without a schedule is not reported; check them by hand`);
  else warn(`${typedConfig}: crons are read from its literal "path" strings only, so a route under api/cron without a schedule there is not reported; check those by hand`);
}
// cron routes: every route a schedule reaches, and every route in the api/cron folder
const routes = new Set();
for (const p of scheduled) {
  const f = routeOf(p);
  if (f) routes.add(f);
  else errors.push(`${cronFile}: schedules ${p}, but there is no route for it → add the route, or fix or remove the entry`);
}
for (const [path, f] of allRoutes) {
  if (!cronFolder(path)) continue;
  routes.add(f);
  if (fromTyped || scheduled.some((p) => routeOf(p) === f)) continue;
  errors.push(dynamic(path)
    ? `${rel(f)}: dynamic cron route that no schedule in vercel.json matches → add one entry per job, with the real path in place of the [segment]`
    : `${rel(f)}: cron route without a schedule in vercel.json → add { "path": "${path}", "schedule": "..." }`);
}
for (const f of routes) if (!checksCron(f)) errors.push(`${rel(f)}: cron route does not compare the authorization header with CRON_SECRET (in the route or a helper it calls) → Bearer check with timingSafeEqual, 500 when unset`);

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
    // the read forms of check_web_layers.mjs: process.env.X, ?.X, ["X"], [`X`] (a template with ${} is dynamic)
    for (const m of code.matchAll(/process\.env(?:\??\.([A-Z_][A-Z0-9_]*)\b|(?:\?\.)?\[\s*(["'`])([A-Z_][A-Z0-9_]*)\2\s*\])/g)) if (live(m)) add(m[1] ?? m[3], `${rel(f)}:${lineOf(m.index)}`);
    for (const m of code.matchAll(/\{([^{}]*)\}\s*=\s*process\.env\b/g)) {
      if (!live(m)) continue;
      for (const part of m[1].split(",")) { const n = part.trim().match(/^([A-Z_][A-Z0-9_]*)/)?.[1]; if (n) add(n, `${rel(f)}:${lineOf(m.index)}`); }
    }
    for (const m of code.matchAll(/process\.env(?:\?\.)?\[\s*`([^`]*\$\{[^`]*)`\s*\]/g)) if (live(m)) warnings.push(`${rel(f)}:${lineOf(m.index)}: dynamic env read \`${m[1]}\`; list its names in ${exFile} by hand`);
  }
  for (const mod of envModules) {
    const { code } = source(mod);
    for (const m of code.matchAll(/(?:^|[{,])[ \t]*([A-Z_][A-Z0-9_]*)\s*:/gm)) add(m[1], `${rel(mod)}:${code.slice(0, m.index).split("\n").length}`);
  }
  for (const [name, at] of read) {
    if (!listed.has(name) && !PLATFORM.test(name) && !PLATFORM_NAMES.has(name)) errors.push(`${at}: reads ${name}, which ${exFile} does not list → add \`${name}=\` there and set it in every deploy environment`);
  }
  // the other way: a listed name no code uses is drift or dead
  if (rel(exPath) === ".env.local.example") warn(`.env.local.example: the standard name is .env.example (git-workflow, Env files) → rename it`);
  const dynamic = warnings.some((w) => w.includes("dynamic env read"));
  const used = new Set(read.keys());
  const repoGithub = gitRoot && !samePath(root, gitRoot) ? walkAll(join(gitRoot, ".github")) : [];   // a subfolder app: the repo's workflows
  for (const f of [...walkAll(root), ...repoGithub]) {
    const text = CODE.test(f) ? source(f).code : (readText(f) ?? "");   // other kinds: comments count, the safe side
    for (const m of text.matchAll(/\b[A-Z][A-Z0-9_]*[A-Z0-9]\b/g)) used.add(m[0]);
  }
  const exLines = readFileSync(exPath, "utf8").split(/\r?\n/);
  const schemaAt = envModules.length ? rel(envModules[0]) : "lib/env.ts";
  for (const name of listed) {
    if (used.has(name) || PLATFORM.test(name) || PLATFORM_NAMES.has(name)) continue;
    const line = exLines.findIndex((l) => new RegExp(`^\\s*(?:export\\s+)?${name}\\s*=`).test(l)) + 1;
    const near = [...read.keys()].filter((r) => !listed.has(r) && (name.startsWith(r) || r.startsWith(name)));
    const msg = `${exFile}:${line}: lists ${name}, which no code uses${near.length ? ` (the code reads ${near.join(", ")})` : ""} → rename it to the name the code reads, or add it to the env module schema (${schemaAt}) when an SDK reads it itself, or remove it (a token only a build tool or the host reads, such as a deploy token, belongs in .env.tools or the host)`;
    if (dynamic) warn(msg); else errors.push(msg);
  }
}

// 4: the CLI upload leaves env files and saved e2e sessions out
// .vercelignore has gitignore rules: the last match wins, and nothing below an ignored folder
// comes back. Returns a test for a file path relative to the app root.
function ignoreMatcher(text) {
  const rules = [];
  for (let line of text.split(/\r?\n/)) {
    line = line.replace(/(?<!\\)\s+$/, "");
    if (!line || line.startsWith("#")) continue;
    const neg = line.startsWith("!");
    let pat = neg ? line.slice(1) : line;
    const dirOnly = pat.endsWith("/");
    if (dirOnly) pat = pat.slice(0, -1);
    const anchored = pat.includes("/");
    pat = pat.replace(/^\//, "");
    const lit = (c) => c.replace(/[.+^${}()|[\]\\*?/]/g, "\\$&");
    const body = pat.replace(/\\(.)|(^|(?<=\/)|\/)\*\*(?=\/|$)(\/?)|(\[[!^])|([.+^${}()|])|(\*+)|\?/g, (m, esc, lead, tail, cls, sym, star) => {
      if (esc) return lit(esc);
      if (lead !== undefined) return lead + (tail ? "(?:.*/)?" : ".+");
      return cls ? "[^/" : sym ? lit(sym) : star ? "[^/]*" : "[^/]";
    });
    try { rules.push({ neg, dirOnly, rx: new RegExp(`^${anchored ? "" : "(?:.*/)?"}${body}$`) }); } catch { /* a malformed [class]: git ignores the line too */ }
  }
  return (file) => {
    const parts = file.split("/");
    for (let i = 1; i <= parts.length; i++) {
      const p = parts.slice(0, i).join("/"), isDir = i < parts.length;
      if (rules.reduce((hit, r) => ((isDir || !r.dirOnly) && r.rx.test(p) ? !r.neg : hit), false)) return true;
    }
    return false;
  };
}

// The path an expression at the start of `text` names, when it is made of literals: "x", `x/${y}`
// (its folder), path.join(__dirname, "x"), or a const with one of these, also an imported one.
// { path, folder } (folder: only the folder is known), or null.
function literalPath(text, file, base, depth = 0) {
  const cut = (p, folder) => (folder ? { path: p.slice(0, p.lastIndexOf("/") + 1), folder } : { path: p, folder });
  const lit = (t) => {
    const m = t.match(/^(?:"([^"\n]*)"|'([^'\n]*)'|`([^`]*)`)\s*(\+?)/);
    if (!m) return null;
    const raw = m[1] ?? m[2] ?? m[3];
    const dyn = m[3] !== undefined && raw.includes("${");
    const open = dyn || m[4] === "+"; // the rest is computed
    const r = cut(dyn ? raw.slice(0, raw.indexOf("${")) : raw, open || raw.endsWith("/"));
    return r.path ? { ...r, open } : null;
  };
  const one = lit(text);
  if (one) return { path: resolve(base, one.path), folder: one.folder };
  const join_ = text.match(/^(?:[\w$]+\.)?(join|resolve)\(((?:[^()]|\(\))*)\)/);
  if (join_) {
    const args = join_[2].split(",").map((x) => x.trim()).filter(Boolean);
    let from = null;
    if (/^(__dirname|import\.meta\.dirname)$/.test(args[0])) { from = dirname(file); args.shift(); }
    else if (args[0] === "process.cwd()") { from = base; args.shift(); }
    let folder = false;
    const segs = [];
    for (const arg of args) {
      const l = lit(arg);
      if (l) segs.push(l.path);
      folder = !l || l.folder; // a trailing slash means a folder on the last part only
      if (!l || l.open) break;
    }
    if (!segs.length) return null;
    // join keeps a leading slash below its first part, resolve restarts at the disk root there
    if (join_[1] === "resolve") return { path: resolve(from ?? base, ...segs), folder };
    return { path: from ? resolve(join(from, ...segs)) : resolve(base, join(...segs)), folder };
  }
  const id = text.match(/^([\w$]+)\s*(?=[,;})\n]|$)/)?.[1];
  if (!id || depth > 3) return null;
  const { code } = source(file);
  const decl = code.match(new RegExp(`(?<![\\w$.])(?:const|let|var)\\s+${esc(id)}\\s*(?::[^=\\n]+)?=\\s*`));
  if (decl) return literalPath(code.slice(decl.index + decl[0].length), file, base, depth + 1);
  for (const m of code.matchAll(/\bimport\s*\{([^{}]*)\}\s*from\s*["']([^"']+)["']/g)) {
    const orig = m[1].split(",").map((x) => x.trim().split(/\s+as\s+/)).find(([o, l = o]) => l === id)?.[0];
    const target = orig && resolveImport(file, m[2]);
    if (target) return literalPath(orig, target, base, depth + 1);
  }
  return null;
}

// what a Playwright run leaves in the tree with session cookies in it: { path, probe, usual },
// probe being a file in that folder
function sessionPaths() {
  const all = walkAll(root);
  const name = (f) => f.split(sep).pop();
  const configs = all.filter((f) => /^playwright[\w.-]*\.config[\w.-]*\.[cm]?[jt]sx?$/.test(name(f)));
  if (!configs.length) return [];
  const out = new Map();
  const add = (abs, probe, usual) => {
    const path = rel(abs);
    const file = probe ? `${path}/${probe}` : path;
    if (path && !path.startsWith("../") && !isAbsolute(path) && !out.has(file)) out.set(file, { path, probe: file, usual });
  };
  // Playwright's default output folders sit next to the nearest package.json, and a relative
  // storageState path is read from the folder the run starts in, normally the same one
  const packageDir = (f) => {
    for (let d = dirname(f); ; d = dirname(d)) if (d === root || existsSync(join(d, "package.json"))) return d;
  };
  for (const c of configs) {
    const own = dirname(c);
    for (const d of new Set([own, packageDir(c)])) {
      add(join(name(d) === "e2e" && d !== root ? dirname(d) : d, "e2e", ".auth"), "state.json", true);
      add(join(d, "test-results"), "trace.zip", true);
      add(join(d, "playwright-report"), "index.html", true);
    }
  }
  // a folder that also holds code or a config is not the state's own: there the file counts
  const shared = (dir) => dir === root || configs.some((c) => c.startsWith(dir + sep)) || all.some((f) => dirname(f) === dir && CODE.test(f));
  for (const f of all.filter((x) => configs.includes(x) || /\.setup\.[cm]?[jt]sx?$|^global[-_.]?setup\.[cm]?[jt]sx?$/i.test(name(x)))) {
    const { code, bare } = source(f);
    for (const m of code.matchAll(/(?<![\w$])storageState(?:["']?\s*:\s*|\s*\(\s*\{[^{}]*?\bpath\b(?:["']?\s*:\s*|\s*(?=[,}]))|\s*\(|(?=\s*[,}]))/g)) {
      const mark = m[0].search(/[:(]/); // a quoted key is a string itself, its colon is not
      if (bare[m.index + Math.max(mark, 0)] === " ") continue; // inside a string
      const call = m[0].endsWith("("); // storageState(), storageState(opts): other code may write it
      // the shorthands { storageState } and storageState({ path }) name a const
      const shorthand = m[0] === "storageState" ? "storageState" : /path\s*$/.test(m[0]) ? "path" : null;
      const value = shorthand ?? code.slice(m.index + m[0].length);
      if (!call && /^(undefined|null|string)\b|^\{/.test(value)) continue; // no file
      const at = `${rel(f)}:${code.slice(0, m.index).split("\n").length}`;
      const hit = call ? null : literalPath(value, f, packageDir(f));
      if (!hit) { warn(`${at}: storageState path is not a literal → check by hand that .vercelignore ignores its folder`); continue; }
      const dir = hit.folder ? hit.path : dirname(hit.path);
      if (!shared(dir)) {
        add(dir, "state.json", false);
        if (!hit.folder) add(dir, hit.path.slice(dir.length + 1), false);
      } else if (hit.folder) warn(`${at}: saves storageState files with computed names in ${rel(dir) || "the app root"}, beside code → save them in e2e/.auth, or check by hand that .vercelignore ignores them`);
      else add(hit.path, "", false);
    }
  }
  return [...out.values()];
}
const toolsEx = readText(join(root, ".env.tools.example"));
const vercelApp = existsSync(vj) || typedConfig || isFile(join(root, ".vercel", "project.json")) || /^\s*(?:export\s+)?VERCEL_TOKEN\s*=/m.test(toolsEx ?? "");
if (vercelApp) {
  const ignore = readText(join(root, ".vercelignore"));
  const fix = "copy templates/secrets/vercelignore.txt of the skills repo to .vercelignore";
  if (ignore === null) {
    errors.push(`.vercelignore: missing, so \`vercel deploy\` uploads .env and .env.tools → ${fix}`);
  } else {
    const ignored = ignoreMatcher(ignore);
    // the usual names, and every env file that is there now (examples excepted)
    let present = [];
    try { present = readdirSync(root, { withFileTypes: true }).filter((e) => !e.isDirectory() && /^\.env(\.|$)/.test(e.name) && !/\.example$/.test(e.name)).map((e) => e.name); } catch { /* unreadable root */ }
    const leak = [...new Set([".env", ".env.local", ".env.tools", ".env.production", ".env.e2e", ...present])].filter((f) => !ignored(f));
    if (leak.length) errors.push(`.vercelignore: does not ignore ${leak.join(", ")} (do not rely on the CLI's defaults) → ignore .env and .env.* (keep only the *.example files), or ${fix}`);
    const named = new Set();
    for (const { path, probe, usual } of sessionPaths()) {
      if (ignored(probe) || named.has(path)) continue;
      named.add(path);
      errors.push(`.vercelignore: does not ignore ${path} (holds the e2e session cookies) → ${usual ? "add the lines from templates/secrets/vercelignore.txt of the skills repo" : `add /${path}`}`);
    }
  }
}

// 5: the build runs the client env check; `next build` alone skips npm's pre script, so the
// commands the skills name are `npm run build`
const pkgText = readText(join(root, "package.json"));
if (pkgText !== null) {
  let scripts = null;
  try { scripts = JSON.parse(pkgText).scripts ?? {}; } catch (e) { errors.push(`package.json: not valid JSON (${e.message})`); }
  const GUARD = /check_web_release\.mjs\s+--client-env|check_env\.py\b[^&|;]*--process-env/;
  if (scripts && !["prebuild", "build"].some((k) => typeof scripts[k] === "string" && GUARD.test(scripts[k]))) {
    errors.push(`package.json: no "prebuild" (or "build") script runs the client env check, so nothing stops a secret in a NEXT_PUBLIC_ value from the host on its way into the client bundle → add "prebuild": "node scripts/check_web_release.mjs --client-env" (after an existing prebuild, chained with &&) and build with npm run build`);
  }
}

if (warnings.length) console.log(warnings.map((w) => `warning: ${w}`).join("\n"));
if (errors.length) {
  console.log(errors.join("\n"));
  console.log(`\n${ME}: ${errors.length} violation(s)`);
  process.exit(1);
}
console.log(`${ME}: ok (${routes.size} cron routes, env example ${exFile})`);
