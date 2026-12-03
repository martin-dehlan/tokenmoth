#!/usr/bin/env node
// skills@c6f9609 (managed by skills/sync.sh, edit it there)
// check_web_ui_rules.mjs: fail when lines ADDED since <base> break the lean web UI rules.
// Existing code never blocks a PR; only new lines are checked.
//
// Usage:  node scripts/check_web_ui_rules.mjs [base-ref]   (default: origin/main)
//         node scripts/check_web_ui_rules.mjs --file <p>   every line of one file (for hooks); may be repeated
//         node scripts/check_web_ui_rules.mjs --all        every line of every file (audit)
// The app root is the nearest folder with package.json, searched upwards from the --file path, or
// from the current directory (up to the git root).
// Exit:   0 clean, 1 violations, 2 cannot run (unknown option, base ref missing, no merge base
//         (shallow clone), not a git repo)
// Scope:  .tsx/.jsx and .ts/.js (cva variant files) under the app root; components/ui/ (generated
//         by shadcn), scripts/, *.config.* and build output are skipped.
// Class rules read string literals only: a class name in a comment or in visible copy is not one.
// Exceptions:
//   .ui-rules-ignore            one path prefix per line (# comments), at the app root
//   ui-rules-ok: <reason>       on the line or the line above, e.g. {/* ui-rules-ok: data color */}
//
// Rules (class strings): palette colors, black/white, arbitrary values (`w-[200px]`, `h-[50vh]`,
// `grid-cols-[1fr_auto]`, `bg-[red]`, `[color:red]`; a value that reads a token, `w-[var(--x)]`,
// passes), gradients, blur, shadows above shadow-sm, `dark:` overrides.
// Rules (JSX): a color, border color or shadow in an inline `style={{ }}`; an icon-size button
// without aria-label / aria-labelledby / title / an sr-only child, its own or those of the tag
// whose `render={<Button />}` it is (a `{...props}` spread may carry the label and passes); a
// Base UI group label (`DropdownMenuLabel`, `SelectLabel`, `Menu.GroupLabel`) inside its popup
// without its group: Base UI throws when the menu opens (see groupLabelOffsets).
import { execFileSync } from "node:child_process";
import { existsSync, readFileSync, readdirSync, realpathSync, statSync } from "node:fs";
import { basename, dirname, join, relative, resolve, sep } from "node:path";

const ME = "check_web_ui_rules";
const stop = (msg) => { console.error(`${ME}: ${msg}`); process.exit(2); };
const fileFlags = [];
const positional = [];
let all = false;
for (let argv = process.argv.slice(2), i = 0; i < argv.length; i++) {
  let a = argv[i], v;
  const eq = a.startsWith("--") ? a.indexOf("=") : -1;
  if (eq !== -1) { v = a.slice(eq + 1); a = a.slice(0, eq); }
  if (a === "--all") all = true;
  else if (a === "--file") {
    v ??= argv[++i];
    if (!v || v.startsWith("--")) stop("--file needs a value");
    fileFlags.push(v);
  } else if (a.startsWith("--")) stop(`unknown option ${a}`);
  else positional.push(a);
}
const base = positional[0] ?? "origin/main";

const real = (p) => { try { return realpathSync(p); } catch { return resolve(p); } };
const isFile = (p) => { try { return statSync(p).isFile(); } catch { return false; } };
const fileArgs = fileFlags.map((f) => join(real(dirname(resolve(f))), basename(f)));
const startDir = fileArgs.length ? dirname(fileArgs[0]) : real(process.cwd());
const git = (...a) => execFileSync("git", a, { encoding: "utf8", maxBuffer: 64 << 20, stdio: ["ignore", "pipe", "ignore"] }).replace(/\s+$/, "");
let gitRoot = null;
try { gitRoot = resolve(git("-C", startDir, "rev-parse", "--show-toplevel")); } catch { /* not a git repo: --all and --file still work */ }
const samePath = (a, b) => (process.platform === "win32" ? a.toLowerCase() === b.toLowerCase() : a === b);
let root = startDir;
while (!existsSync(join(root, "package.json"))) {
  const up = dirname(root);
  if ((gitRoot && samePath(root, gitRoot)) || up === root) { root = gitRoot ?? startDir; break; }
  root = up;
}
const rel = (p) => relative(root, p).split(sep).join("/");

const ignore = ["components/ui/"];
const ig = join(root, ".ui-rules-ignore");
if (isFile(ig)) for (const l of readFileSync(ig, "utf8").split(/\r?\n/)) { const s = l.replace(/#.*/, "").trim(); if (s) ignore.push(s); }
const inScope = (r) => /\.(tsx|jsx|ts|js|mts|mjs)$/.test(r) && !/\.d\.m?ts$|(^|\/)[\w.-]+\.config\.m?[jt]s$/.test(r) && !r.startsWith("..") && !ignore.some((p) => r.startsWith(p))
  && !/(^|\/)(node_modules|\.next|dist|build|coverage|components\/ui)\/|^scripts\//.test(r);

// palette names: tailwindcss theme.css (--color-*)
const PALETTE = "red|orange|amber|yellow|lime|green|emerald|teal|cyan|sky|blue|indigo|violet|purple|fuchsia|pink|rose|slate|gray|zinc|neutral|stone|mauve|olive|mist|taupe";
// side borders (border-b-, border-s-) and offset/inset/drop/text variants carry a color too
const UTIL = "bg|text|border(?:-[trblxyse])?|(?:inset-)?ring|ring-offset|outline|fill|stroke|from|via|to|divide|decoration|(?:inset-|drop-|text-)?shadow|accent|caret|placeholder";
const RULES = [
  [new RegExp(`(?<![\\w-])(?:[a-z0-9-]+:)*(${UTIL})-(${PALETTE})-\\d{2,3}\\b`), "palette color; use a token (bg-primary, text-success, text-muted-foreground)"],
  [new RegExp(`(?<![\\w-])(?:[a-z0-9-]+:)*(${UTIL})-(black|white)(?![\\w-])`), "black/white; use a token (bg-background, text-foreground, bg-overlay)"],
  [/(?<![\w-])(?:[a-z0-9-]+:)*bg-(gradient|linear|radial|conic)(?![\w])|(linear|radial|conic)-gradient\(/, "gradient (AI slop)"],
  [/(?<![\w-])(?:[a-z0-9-]+:)*backdrop-blur|(?<![\w-])blur-(md|lg|xl|2xl|3xl)\b/, "blur / glassmorphism (AI slop)"],
  [/(?<![\w-])dark:[a-z[]/, "dark: override; redefine the token under .dark instead"],
  [/(?<![\w-])(?:drop-|text-)?shadow-(md|lg|xl|2xl|\[)/, "shadow above shadow-sm in a feature component (overlays get theirs from components/ui)"],
];
// util-[value] not followed by ":" (that is a variant: data-[state=open]:, also named:
// group-data-[state=open]/collapsible:), and [property:value]
const ARBITRARY = /(?<![\w-])-?([a-z][a-z0-9]*(?:-[a-z0-9]+)*)-\[([^\]\s]+)\](?!(?:\/[\w-]+)?:)/g;
const ARB_PROP = /(?<![\w-])\[(color|background|background-color|background-image|border|border-color|outline-color|fill|stroke|box-shadow|text-shadow|caret-color|accent-color|text-decoration-color|font-size|filter|backdrop-filter):([^\]\s]+)\](?!:)/g;
const TOKEN_REF = /var\(--|^--/;
const COLOR_VALUE = /^(#[0-9a-f]{3,8}$|(rgb|hsl|hwb|lab|lch|oklab|oklch|color|color-mix)a?\(|color:)/i;
const COLOR_UTIL = new RegExp(`^(${UTIL})$`);
const MSG_COLOR = "arbitrary color; use a token";
const MSG_VALUE = "arbitrary value; use the scale or add a token in @theme";
const MSG_STYLE = "inline style color; use a token class (data colors: mark ui-rules-ok)";
const STYLE_KEY = /[{,]\s*["']?(color|background|backgroundColor|fill|stroke|boxShadow|textShadow|caretColor|accentColor|(?:border|outline|textDecoration|column)[A-Za-z]*Color)["']?\s*(?=[:,}])/g;
const STYLE_BORDER = /[{,]\s*["']?(?:border(?:Top|Right|Bottom|Left|Block|Inline|BlockStart|BlockEnd|InlineStart|InlineEnd)?|outline)["']?\s*:\s*(["'`])([^"'`\n]*)\1/g;
const COLOR_LITERAL = /#[0-9a-f]{3,8}\b|\b(?:rgb|hsl|hwb|lab|lch|oklab|oklch|color|color-mix)a?\(|\b(?:black|white|red|green|blue|yellow|orange|purple|pink|gray|grey|silver|maroon|navy|teal|olive|lime|aqua|cyan|magenta|fuchsia|brown|gold|indigo|violet|beige|tan|crimson|coral|salmon|khaki|turquoise)\b/i;
const ESCAPE = /ui-rules-ok:\s*\S/;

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


// the JSX opening tag that starts at offset s of `bare`: its end, whether it self-closes, and
// whether it spreads props ({...props}) at the top level
function openTag(bare, s) {
  let depth = 0, spread = false, top = ""; // top: the tag without its {…} prop values
  for (let i = s + 1; i < bare.length; i++) {
    const c = bare[i];
    if (c === "{") { if (depth === 0 && /^\{\s*\.\.\./.test(bare.slice(i, i + 40))) spread = true; depth++; }
    else if (c === "}") depth--;
    else if (c === ">" && depth === 0 && bare[i - 1] !== "=") return { end: i, self: bare[i - 1] === "/", spread, top };
    else if (depth === 0) top += c;
  }
  return { end: bare.length, self: true, spread, top };
}

// is the icon-size element whose `size=` sits at offset o labelled? Checks its own opening tag
// (the nearest one that is still open at o), then its children for an sr-only text. An element
// given as `render={<Button … />}` gets the enclosing tag's props and children (Base UI merges
// them), so that tag is judged too.
function iconLabelled(code, bare, o) {
  const from = Math.max(0, o - 4000);
  for (const m of [...bare.slice(from, o).matchAll(/<([A-Z][\w.]*)/g)].reverse()) {
    const s = from + m.index;
    const t = openTag(bare, s);
    if (t.end < o) continue; // an element inside an earlier prop: icon={<Send />}
    if (t.spread || /\baria-label(ledby)?=|\btitle=/.test(t.top)) return true;
    if (!t.self) {
      const rest = code.slice(t.end);
      const close = rest.indexOf(`</${m[1]}`);
      if (/sr-only/.test(close === -1 ? rest : rest.slice(0, close))) return true;
    }
    if (!/\brender=\{$/.test(bare.slice(from, s).trimEnd())) return false;
  }
  return true;
}

// Base UI group labels throw outside their group. A label is judged only inside its own family's
// popup, and fails when the matching group is not open between that popup and the label:
//   <X>Label    (X = DropdownMenu, ContextMenu, Menubar, any *Menu, Select, Combobox)
//               popup <X>Content / <X>SubContent, group <X>Group or, for menus, <X>RadioGroup
//   <Ns>.GroupLabel   popup <Ns>.Popup, group <Ns>.Group or <Ns>.RadioGroup (menus only have one)
// Menu.RadioGroup provides the group context too (Base UI MenuRadioGroup). A label with no popup
// of its family above it (a component's root, a subcomponent, SidebarGroupLabel) is not judged.
// Known false positive: a label inside a self-closing group's `render={...}` callback (the walk sees
// no open group); escape that line with `ui-rules-ok: <reason>`.
function labelFamily(name) {
  let m = name.match(/^(\w*Menu|Menubar|Select|Combobox)Label$/);
  if (m) return { popups: [`${m[1]}Content`, `${m[1]}SubContent`], groups: [`${m[1]}Group`, `${m[1]}RadioGroup`] };
  m = name.match(/^([\w.]+)\.GroupLabel$/);
  if (m) return { popups: [`${m[1]}.Popup`], groups: [`${m[1]}.Group`, `${m[1]}.RadioGroup`] };
  return null;
}
// Walks the JSX tags of `bare` with a stack of open elements. A `<` right after an identifier, `)`
// or `]` (but not after `return`) is a type argument or a comparison, not a tag; `<T extends X>`
// and `<T,>` are generic parameters; a bare `<` with no name is a tag only as a fragment `<>`.
function groupLabelOffsets(bare) {
  const out = [], stack = [];
  for (const m of bare.matchAll(/<(\/?)([A-Za-z][\w.]*)?(?=[\s/>,])/g)) {
    const [, closing, name = ""] = m;
    const after = bare.slice(m.index + m[0].length, m.index + m[0].length + 12);
    if (!name && !after.startsWith(">")) continue;          // `a < b`, `x <= y`
    if (!closing && name) {
      const before = bare.slice(Math.max(0, m.index - 12), m.index);
      if (!/(^|[^\w$.)\]])\s*$|(^|[^\w$.])return\s*$/.test(before)) continue;
      if (/^\s*,|^\s+extends\b/.test(after)) continue;      // generic parameters
    }
    if (closing) {
      const k = stack.lastIndexOf(name);
      if (k !== -1) stack.length = k;
      continue;
    }
    const fam = labelFamily(name);
    if (fam) {
      let p = stack.length - 1;
      while (p >= 0 && !fam.popups.includes(stack[p])) p--;
      if (p >= 0 && !stack.slice(p + 1).some((e) => fam.groups.includes(e))) out.push(m.index);
    }
    const t = openTag(bare, m.index);
    if (!t.self) stack.push(name);
  }
  return out;
}

function check(r, raw, only) {
  const { code, bare, str } = scan(raw, JSX_FILE.test(r));
  const L = raw.split(/\r?\n/), S = str.split(/\r?\n/);
  const starts = [0];
  for (let i = 0; i < raw.length; i++) if (raw[i] === "\n") starts.push(i + 1);
  const lineOf = (o) => { let lo = 0, hi = starts.length - 1; while (lo < hi) { const mid = (lo + hi + 1) >> 1; if (starts[mid] <= o) lo = mid; else hi = mid - 1; } return lo; };
  const found = new Map(); // line index -> Set(message)
  const hit = (n, msg, also = n) => {
    if (only && !only.has(n + 1)) return;
    if ([n, n - 1, also, also - 1].some((k) => ESCAPE.test(L[k] ?? ""))) return;
    if (!found.has(n)) found.set(n, new Set());
    found.get(n).add(msg);
  };
  S.forEach((s, n) => {
    if (!s.trim()) return;
    for (const [rx, msg] of RULES) if (rx.test(s)) hit(n, msg);
    for (const m of s.matchAll(ARBITRARY)) {
      const [, util, value] = m;
      if (TOKEN_REF.test(value) || util === "content" || /^(drop-|text-)?shadow$/.test(util)) continue;
      hit(n, COLOR_VALUE.test(value) || (COLOR_UTIL.test(util) && /^[a-z]+$/i.test(value)) ? MSG_COLOR : MSG_VALUE);
    }
    for (const m of s.matchAll(ARB_PROP)) if (!TOKEN_REF.test(m[2])) hit(n, /color|background|fill|stroke|border|shadow/.test(m[1]) ? MSG_COLOR : MSG_VALUE);
  });
  // style={{ ... }}: color keys (also shorthand `{ color }`), shadows, a border with a color in it
  for (const m of bare.matchAll(/\bstyle=\{\{/g)) {
    const open = m.index + 6;
    let depth = 0, end = open;
    for (; end < bare.length; end++) { if (bare[end] === "{") depth++; else if (bare[end] === "}" && --depth === 0) break; }
    const obj = code.slice(open, end + 1), plain = bare.slice(open, end + 1);
    const at = lineOf(m.index);
    for (const k of plain.matchAll(STYLE_KEY)) hit(lineOf(open + k.index + k[0].length - 1), MSG_STYLE, at);
    for (const k of obj.matchAll(STYLE_BORDER)) if (COLOR_LITERAL.test(k[2])) hit(lineOf(open + k.index + k[0].length - 1), MSG_STYLE, at);
  }
  for (const m of code.matchAll(/\bsize=(?:\{\s*)?["'`]icon/g)) {
    if (bare[m.index] === code[m.index] && !iconLabelled(code, bare, m.index)) hit(lineOf(m.index), "icon-only button without aria-label");
  }
  for (const o of groupLabelOffsets(bare)) hit(lineOf(o), "group label outside its group; wrap it in the matching *Group (Base UI throws on open)");
  return [...found].sort((a, b) => a[0] - b[0]).flatMap(([n, msgs]) => [...msgs].map((msg) => `${r}:${n + 1}: ${msg}\n    ${L[n].trim()}`));
}

// files under dir; a broken symlink is skipped, a symlinked folder is not entered
function walk(dir, out = []) {
  let entries = [];
  try { entries = readdirSync(dir, { withFileTypes: true }); } catch { return out; }
  for (const e of entries) {
    if (e.name === "node_modules" || e.name.startsWith(".")) continue;
    const p = join(dir, e.name);
    if (e.isDirectory()) walk(p, out);
    else if (e.isFile() || (e.isSymbolicLink() && isFile(p))) out.push(p);
  }
  return out;
}

const targets = new Map(); // abs path -> Set(lines) | null (all lines)
if (fileArgs.length) for (const f of fileArgs) targets.set(f, null);
else if (all) for (const f of walk(root)) targets.set(f, null);
else {
  if (!gitRoot) stop("not a git repository; use --all or --file <path>");
  try { git("-C", root, "rev-parse", "--verify", "--quiet", `${base}^{commit}`); }
  catch { stop(`base ref '${base}' not found (CI needs fetch-depth: 0)`); }
  // a shallow clone can have the base ref but not the history down to the fork point
  let from;
  try { from = git("-C", root, "merge-base", base, "HEAD"); }
  catch { stop(`no merge base between '${base}' and HEAD (shallow clone? CI needs fetch-depth: 0)`); }
  // one diff from the merge base to the working tree: committed and uncommitted lines share the
  // working tree's line numbers, which are the ones check() reads
  let cur;
  for (const l of git("-C", root, "-c", "core.quotePath=false", "diff", "-U0", "--no-color", "--no-ext-diff", "--no-textconv", "--src-prefix=a/", "--dst-prefix=b/", from).split("\n")) {
    if (l.startsWith("+++ ")) {
      let p = l.slice(4).replace(/\t$/, "");
      if (p.startsWith('"')) p = JSON.parse(p); // still quoted when the path has control chars
      cur = p === "/dev/null" ? undefined : resolve(gitRoot, p.replace(/^b\//, ""));
      if (cur && !targets.has(cur)) targets.set(cur, new Set());
      continue;
    }
    const h = l.match(/^@@ -\d+(?:,\d+)? \+(\d+)(?:,(\d+))? @@/);
    if (h && cur) { const s = +h[1], c = h[2] === undefined ? 1 : +h[2]; for (let i = s; i < s + c; i++) targets.get(cur)?.add(i); }
  }
  for (const f of git("-C", root, "-c", "core.quotePath=false", "ls-files", "--others", "--exclude-standard", "--full-name").split("\n").filter(Boolean)) targets.set(resolve(gitRoot, f), null);
}

const errors = [];
let files = 0;
for (const [f, only] of targets) {
  const r = rel(f);
  if (!inScope(r) || !isFile(f)) continue;
  if (only && only.size === 0) continue;
  files++;
  errors.push(...check(r, readFileSync(f, "utf8"), only));
}

if (errors.length) {
  console.log(errors.join("\n"));
  console.log(`\n${ME}: ${errors.length} violation(s). Escape a justified line with \`ui-rules-ok: <reason>\`.`);
  process.exit(1);
}
console.log(`${ME}: ok (${files} files)`);
