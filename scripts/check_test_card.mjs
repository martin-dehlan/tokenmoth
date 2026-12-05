#!/usr/bin/env node
// skills@25474e4 (managed by skills/sync.sh, edit it there)
// check_test_card.mjs: a milestone's test card hands the owner only what no browser run can check.
// Card format and owner reasons: web-release references/test-plan.md, section 4.
//
// Usage:  node scripts/check_test_card.mjs <card.md>      the card before `gh issue create`
//         gh issue view <n> --json body -q .body | node scripts/check_test_card.mjs -
// Spec paths are resolved from the app root: the nearest folder with package.json, searched
// upwards from the current directory (up to the git root).
// Exit:   0 clean, 1 violations, 2 cannot run (no card given, file missing, unknown option, or
//         a spec it cannot read: nesting too deep, or a skip in a .tsx/.jsx spec)
//
// Rules:
//   1. The card links the agent run: a "**Agent run:**" line with a URL or a path.
//   2. Every checklist row (-, *, + or 1. followed by [ ] / [x]) says who ran it:
//      "(agent: <spec>)" or "(owner: <reason>)". The markers stay in English in any card language.
//   3. An agent row names a *.spec.* file under the app root's e2e/ that exists (a unit spec
//      elsewhere is no browser run), and is ticked: a failing spec is fixed before the card goes
//      out, not handed to the owner. It starts with an id "A<n> · " (bold or not, "**A2** · " too),
//      and its spec has a test titled with that id ("A2 · ..."), not skipped, so the row and the
//      run's result line stay one thing. Skips are read in .ts/.js specs only: a .tsx/.jsx spec
//      with a skip stops the check (move the skipped tests to a .ts spec).
//   4. An owner row gives a reason from OWNER_REASONS; anything else is a spec still to write.
//      At most one row is `taste` (the look at the screenshots), else taste hides missing specs.
//   5. No template placeholder is left (<url>, <sha>, <case>, <steps> ...).
//   6. A command the owner runs names the machine it runs on (git-workflow
//      references/owner-steps.md): in an owner row (not a taste row: the owner only looks there)
//      or its indented lines, a code block tagged with a shell (sh, bash, zsh, shell, powershell,
//      pwsh, ps1, cmd, bat; console only when a line in it starts with a prompt) or a code span
//      that starts with a prompt ($ and a command, PS>, PS C:\app>; `$ 12,00` is a price). A
//      powershell, pwsh, ps1, cmd or bat tag and a PS prompt name Windows, a zsh tag the Mac;
//      otherwise the row's prose names it (Mac, macOS, MacBook, Windows, Linux, PowerShell, pwsh,
//      zsh, Command Prompt, Terminal.app); fence lines and block content do not count as prose.
//      Known misses: an untagged block; an unindented fence after the owner row (it ends the
//      row); shell-session and sh-session tags; an inline command without a prompt; a machine
//      word anywhere in the row ("two browser windows", a URL), so a bash block on a row that
//      says "Windows PC" passes; a PS prompt span lets a bash block in the same row pass; and a
//      machine named on an unindented continuation line, which ends the row.
//   7. Owner steps the owner can do now, each console screen with its deep link and account
//      (git-workflow references/owner-steps.md, rules 2 and 3). In an owner row (not taste) or
//      its indented lines, outside code blocks: the row's steps (the text after "(owner: ...):",
//      not its title) or a numbered step fails when it starts with "Wait", "Waits", "Waiting",
//      "Warte", "Warten", "Wartet", or with "Once", "After" or "Sobald" and the line has both a
//      merge word (merged, merging, merges, gemerged, gemergt) and a PR reference (#42, PR,
//      pull request, a /pull/ URL). A screen title "**Screen <n> · <name>**" needs an http(s)
//      URL on its title line and an "Account:" line (bold or not; "Account: not known yet, step
//      1 finds it" counts) before the next title or the row's end, unless the title line has no
//      URL and says "on the" or "on your" (a device or desktop app screen; the marker stays
//      English like "Screen" and "Account:"). Known misses: a screen title or marker in another
//      language ("Bildschirm 1", "auf dem iPhone" fails as a console screen), a wait worded
//      otherwise ("As soon as ...", "Nachdem #42 gemergt ist", "When the deploy is done"), a
//      wait on something that is no PR ("Once the build is merged"), a step that waits in the
//      middle of its line, a console title that says "on the" or "on your" ("· on the Supabase
//      dashboard" skips the deep-link and Account checks, which is why "in the" is not a device
//      marker), a URL on the title that is not the deep link, and an "Account:" line that names
//      no real login.
import { execFileSync } from "node:child_process";
import { existsSync, readFileSync, realpathSync, statSync } from "node:fs";
import { dirname, join, relative, resolve, sep } from "node:path";

const ME = "check_test_card";
const OWNER_REASONS = ["real-money", "real-signature", "real-account", "third-party", "decision", "taste"];
const stop = (msg) => { console.error(`${ME}: ${msg}`); process.exit(2); };

const args = process.argv.slice(2);
if (args.length !== 1) stop("usage: node scripts/check_test_card.mjs <card.md | ->");
const [card] = args;
if (card !== "-" && card.startsWith("-")) stop(`unknown option ${card}`);
let text;
if (card === "-") text = readFileSync(0, "utf8");
else {
  try { if (!statSync(card).isFile()) throw new Error(); } catch { stop(`${card}: file not found`); }
  text = readFileSync(card, "utf8");
}

let cwd = process.cwd();
try { cwd = realpathSync(cwd); } catch { /* keep */ }
let gitRoot = null;
try { gitRoot = resolve(execFileSync("git", ["rev-parse", "--show-toplevel"], { encoding: "utf8", stdio: ["ignore", "pipe", "ignore"] }).trim()); } catch { /* not a git repo */ }
let root = cwd;
while (!existsSync(join(root, "package.json"))) {
  const up = dirname(root);
  if ((gitRoot && root === gitRoot) || up === root) { root = cwd; break; }
  root = up;
}
const isFile = (p) => { try { return statSync(p).isFile(); } catch { return false; } };

const errors = [];
const lines = text.split(/\r?\n/);
const PLACEHOLDER = /<(url|sha|case|reason|steps|what must show|what it asserts|link(?:[ ,.…][^>]*)?|deep link(?:[ ,.…][^>]*)?|login(?:[ ,.…][^>]*)?|n|file|list|milestone|spec)>/i;
const ROW = /^\s*(?:[-*+]|\d+[.)])\s+\[( |x|X)\]\s+(.*)$/;
const WHO = /\((agent|owner):\s*([^)]*)\)/i;
let run = false, agent = 0, owner = 0, taste = 0, fence = false;
const SPEC = /\.spec\.[cm]?[jt]sx?$/;
// a test or describe titled "<id> · ..." in the spec, not in a comment, not skipped. test.skip,
// test.fixme and test.fail (passes on failure) do not match the title pattern. Skipped too: a test
// inside a describe.skip/.fixme block, and what a test.skip() or test.fixme() without arguments
// sits in: the innermost test call around it (at any depth of callbacks, steps or helpers inside
// that test), else the innermost describe, else the file. So a bare test.skip() outside a test body
// counts for its whole describe or file; call it in the test. A conditional skip
// (test.skip(cond)) still counts: whether it skipped shows only in the run; a literal true does
// not. Calls are known by name: a local function named `it` is taken as a test. JSX is not read: a
// .tsx/.jsx spec is read by its titles alone (comment lines dropped), and one that skips anything
// stops the check, since its blocks cannot be measured. A spec the scan cannot read (nesting past
// MAX_NEST, parentheses that do not balance after the scan) stops it too: guessing a range could
// make a skipped test count.
const SKIP_CALL = /\b(?:test|it|describe)(?:\.(?:describe|serial|parallel))*\.(?:skip|fixme)\s*\(/;
function hasTest(file, id) {
  const raw = readFileSync(file, "utf8");
  const title = new RegExp(`\\b(test|it)(\\.(only|describe|serial|parallel))*\\(\\s*["'\`]${id} ·`, "g");
  if (/\.[jt]sx$/.test(file)) {
    const src = raw.split(/\r?\n/).map((l) => (/^\s*(\/\/|\/\*|\*)/.test(l) ? "" : l)).join("\n");
    const skip = src.match(SKIP_CALL);
    if (skip) throw new Unreadable(src, skip.index, null);
    return title.test(src);
  }
  // one pass over the file: comments blanked in `src` (strings such as "/api/*" kept), strings
  // blanked too in `bare`; its parentheses must balance, else the scan misread something and the
  // spec is unreadable (exit 2) rather than measured wrong
  comments = []; strings = [];
  closing(raw, 0, "\0");
  const blank = (text, spans) => { const ch = text.split(""); for (const [a, b] of spans) for (let k = a; k < b; k++) if (ch[k] !== "\n") ch[k] = " "; return ch.join(""); };
  const src = blank(raw, comments), bare = blank(src, strings);
  comments = strings = null;
  const skipped = [];
  // one pass over the parentheses: a describe.skip/.fixme call is skipped whole; a bare skip counts
  // for the innermost test call around it, else the innermost describe, else the file
  // bare: no arguments, or a literal `true` first (`test.skip(true, "not built")` always skips)
  const bareSkips = new Set([...bare.matchAll(/\btest\.(?:skip|fixme)\s*\(\s*(?:true\s*[,)]|\))/g)].map((m) => m.index));
  const callsAt = (re) => new Map([...bare.matchAll(re)].map((m) => [m.index + m[0].length - 1, m.index]));
  const testAt = callsAt(/(?<![\w$.])(?:test|it)(?:\.(?:only|fixme|fail|skip|slow))*\(/g);
  const descAt = callsAt(/(?<![\w$.])(?:test\.)?describe(?:\.(?:only|serial|parallel|skip|fixme))*\(/g);
  const descSkip = new Set(callsAt(/(?<![\w$.])(?:test\.)?describe(?:\.(?:serial|parallel))?\.(?:skip|fixme)\(/g).keys());
  // each level: [innermost test "(", innermost describe "(", its own "("]; a call that holds a skip
  // gets its range when its ")" is reached, so the pass stays linear
  const stack = [[-1, -1, -1]], hit = new Map(); // "(" of a call that holds a skip -> its range
  for (let i = 0; i < bare.length; i++) {
    const c = bare[i];
    if (bareSkips.has(i)) {
      const [t, d] = stack.at(-1), at = t >= 0 ? t : d;
      if (!hit.has(at)) { const range = at >= 0 ? [testAt.get(at) ?? descAt.get(at), src.length] : [0, src.length]; hit.set(at, range); skipped.push(range); }
    }
    if (c === "(") { const [t, d] = stack.at(-1); stack.push([testAt.has(i) ? i : t, descAt.has(i) ? i : d, i]); }
    else if (c === ")" && stack.length > 1) {
      const at = stack.pop()[2];
      if (hit.has(at)) hit.get(at)[1] = i;
      if (descSkip.has(at)) skipped.push([descAt.get(at), i]);
    }
  }
  // how many skipped ranges cover each offset (difference array), so each title is one lookup
  const cover = new Int32Array(src.length + 2);
  for (const [a, b] of skipped) { cover[a]++; cover[b]--; }
  for (let k = 1; k < cover.length; k++) cover[k] += cover[k - 1];
  // titles only on lines main reads too: a misread template must not bring back a commented-out test
  const rawLines = raw.split("\n");
  const titled = src.split("\n").map((l, k) => (/^\s*(\/\/|\/\*|\*)/.test(rawLines[k]) ? " ".repeat(l.length) : l)).join("\n");
  for (const m of titled.matchAll(title)) if (!cover[m.index]) return true;
  return false;
}
const readsTest = (abs, spec, id) => {
  try { return hasTest(abs, id); } catch (e) {
    if (!(e instanceof Unreadable)) throw e;
    stop(e.why ? `cannot read ${spec}:${e.line}: ${e.why}` : `cannot read skips in ${spec}:${e.line} (.tsx/.jsx): move the skipped tests to a .ts spec`);
  }
};
class Unreadable extends Error {
  constructor(src, at, why) { super(why ?? "skip in a JSX spec"); this.line = src.slice(0, at).split("\n").length; this.why = why; }
}
// the offset of the ")" (or `end`) that closes the call whose "(" ends just before `i`. skipCode
// calls itself for ${} in templates; past MAX_NEST levels the spec is unreadable.
const MAX_NEST = 64;
let nest = 0;
let comments = null, strings = null; // [start, end] of each comment / string the scan passes, when collecting
let scanned = "";
const closing = (src, i, end = ")") => { nest = 0; scanned = src; return skipCode(src, i, end); };
// before a "/" these start a regex (scan() of check_web_release.mjs uses the same rule)
const REGEX_AFTER = /(^|[^\w$.])(return|typeof|case|void|throw|in|of|do|else|yield|await)\s*$|=>\s*$/;
// scan code from `i` to the `end` bracket at depth 0 and return its offset (src.length if none).
// Strings, templates (with ${} nested), regex literals and comments are skipped, so "// don't",
// /\)/ or `${a ? `(` : ")"}` move no bracket. A "/" starts a regex after an operator, an opening
// bracket, a keyword such as return, or at a line start.
function skipCode(src, i, end) {
  if (++nest > MAX_NEST) throw new Unreadable(scanned, i, "nesting too deep");
  try { return skipCodeIn(src, i, end); } finally { nest--; }
}
function skipCodeIn(src, i, end) {
  const open = end === ")" ? "(" : "{";
  const whole = end === "\0"; // the whole-file pass: parentheses must balance
  const parens = [];
  let depth = 0, last = "", divTo = -1; // up to divTo a "/" is a division: a regex found no end there
  // `x! / 2` is a TypeScript non-null assertion before a division, not a negation before a regex
  const opener = () => last === "" || ("(,=:[!&|?{};".includes(last) && !(last === "!" && /[\w$)\]]!\s*$/.test(src.slice(Math.max(0, i - 40), i))))
    || REGEX_AFTER.test(src.slice(Math.max(0, i - 12), i));
  while (i < src.length) {
    const c = src[i], d = src[i + 1];
    if (c === "/" && (d === "/" || d === "*")) {
      const e = d === "/" ? src.indexOf("\n", i) : src.indexOf("*/", i + 2);
      const stopAt = e === -1 ? src.length : d === "/" ? e : e + 2;
      comments?.push([i, stopAt]);
      i = stopAt; continue;
    }
    if (c === '"' || c === "'") {
      const from = i + 1;
      for (i++; i < src.length && src[i] !== c && src[i] !== "\n"; i++) if (src[i] === "\\") i++;
      strings?.push([from, i]);
      i++; last = c; continue;
    }
    if (c === "`") {
      let from = i + 1;
      for (i++; i < src.length && src[i] !== "`"; i++) {
        if (src[i] === "\\") i++;
        else if (src[i] === "$" && src[i + 1] === "{") { strings?.push([from, i]); i = skipCode(src, i + 2, "}"); from = i + 1; }
      }
      strings?.push([from, i]);
      i++; last = c; continue;
    }
    if (c === "/" && i >= divTo && opener()) {
      const from = i + 1;
      let cls = false;
      for (i++; i < src.length && src[i] !== "\n" && (cls || src[i] !== "/"); i++) {
        if (src[i] === "\\") i++;
        else if (src[i] === "[") cls = true;
        else if (src[i] === "]") cls = false;
      }
      if (src[i] !== "/") { divTo = i; i = from; last = "/"; continue; } // a regex never spans a line: a division
      strings?.push([from, i]);
      i++; last = "/"; continue;
    }
    if (whole && c === "(") parens.push(i);
    else if (whole && c === ")") { if (!parens.length) throw new Unreadable(scanned, i, "this ) closes no parenthesis (a `/` misread above it?)"); parens.pop(); }
    if (c === open) depth++;
    else if (c === end && depth-- === 0) return i;
    if (c > " ") last = c;
    i++;
  }
  if (whole && parens.length) throw new Unreadable(scanned, parens.at(-1), "a parenthesis opened here is not closed (a `/` misread below it?)");
  return src.length;
}
// a URL, a Markdown link to one or to a path, ./ or ../ path, or a path with a file extension or a
// trailing slash (so `n/a` and `TBD` do not count)
const RUN_LINK = /^(https?:\/\/\S+|\[[^\]]*\]\((https?:\/\/|\.{0,2}\/)[^)]+\)|\.{1,2}\/\S+|[\w.-]+\/[\w./-]*(\.\w+|\/)(\s|$))/;

// rule 6: the owner row being read and its indented lines, until the next row, a heading or an
// unindented line
const PROMPT = /^\s*(?:\$\s+[^\s\d]|PS(?: [A-Za-z]:[^>]*)?>)/; // no command starts with a digit
const PS_PROMPT = /^\s*PS(?: [A-Za-z]:[^>]*)?>/;
const SHELL_FENCE = /^(sh|bash|zsh|shell|powershell|pwsh|ps1|cmd|bat)$/i; // console: see consoleFence
const NAMED_FENCE = /^(zsh|powershell|pwsh|ps1|cmd|bat)$/i;
const MACHINE = /\b(mac|macos|macbook|windows|linux|powershell|pwsh|zsh)\b|command prompt|terminal\.app/i;
let block = null; // { at, text: the row's prose, cmd, machine }
let consoleFence = false; // inside a console block of an owner row: a prompt line makes it a command
// the first prompt span in a line: { cmd, machine } or null
const promptSpan = (l) => {
  for (const m of l.matchAll(/`([^`\n]+)`/g)) if (PROMPT.test(m[1])) return { cmd: `\`${m[1]}\``, machine: PS_PROMPT.test(m[1]) };
  return null;
};
const addCommand = (c) => { if (!c) return; block.cmd ??= c.cmd; if (c.machine) block.machine = true; };
// rule 7: steps that wait, and screen blocks without their deep link or account
const WAIT = /^(?:wait(?:ing|s)?|warte[nt]?)\b(?![*_\s]*on\s*[*_]*:)/i; // "**Waits on:**" is the marker rule 3 asks for
const WAIT_MERGE = /^(?:once|after|sobald)\b/i;
const MERGE = /\b(?:merg(?:ed|ing|es)|gemerg(?:ed|t))\b/i;
const PR_REF = /#\d+|\bPR\b|\bpull request\b|\/pull\/\d+/i;
const STEP = /^\s*\d+[.)]\s+(?!\[[ xX]\])(.*)$/;
const SCREEN = /^\s*\*\*Screen\s+\d+\s*·[^*]*\*\*(.*)$/i;
const DEEP_LINK = /https?:\/\/[^\s<>]/;
const DEVICE = /\bon (?:the|your)\b/i;
const ACCOUNT = /^\s*(?:\*\*|__)?Account:(?:\*\*|__)?\s*\S/i;
const waits = (at, t) => {
  const s = t.replace(/^[\s*_"'„“]+/, "");
  if (WAIT.test(s) || (WAIT_MERGE.test(s) && MERGE.test(s) && PR_REF.test(s))) errors.push(`${at}: owner step waits ("${s.slice(0, 40)}"); a step is what the owner can do now: put the PR or issue it waits on in a "**Waits on:** <link>" line above the steps, or fold a wait inside the flow into the checkpoint ("✓ after up to two minutes the status says ...")`);
};
let screen = null; // { at, account } of the console screen being read
const endScreen = () => {
  if (screen && !screen.account) errors.push(`${screen.at}: screen block has no "Account:" line; name the login the owner signs in with, or write "Account: not known yet, step 1 finds it" and make step 1 find it out`);
  screen = null;
};
const ownerLine = (line, at) => {
  const sc = line.match(SCREEN);
  if (sc) {
    endScreen();
    const url = DEEP_LINK.test(sc[1]);
    if (!url && DEVICE.test(sc[1])) return;
    if (!url) errors.push(`${at}: screen block has no deep link on its title line; put the URL of that exact page there, project ref or service id filled in (a device screen says "· on the <device>")`);
    screen = { at, account: false };
    return;
  }
  if (screen && ACCOUNT.test(line)) screen.account = true;
  const step = line.match(STEP);
  if (step) waits(at, step[1]);
};
const endBlock = () => {
  if (block?.cmd && !block.machine && !MACHINE.test(block.text)) errors.push(`${block.at}: owner row has a command (${block.cmd}) and names no machine; put it in a block tagged with the shell of the machine the owner is at (powershell on Windows, zsh on a Mac), or give the web UI steps instead`);
  endScreen();
  block = null;
};

lines.forEach((line, i) => {
  const at = `line ${i + 1}`;
  const fenceLine = /^\s*(```|~~~)/.test(line);
  if (!fence && block && line.trim() && (!/^\s/.test(line) || ROW.test(line))) endBlock();
  if (block && fenceLine && !fence) {
    const tag = line.replace(/^\s*(```|~~~)/, "").trim().split(/\s/)[0];
    consoleFence = /^console$/i.test(tag);
    if (SHELL_FENCE.test(tag)) addCommand({ cmd: `a ${tag} block`, machine: NAMED_FENCE.test(tag) });
  } else if (block && fence && !fenceLine) {
    if (consoleFence && PROMPT.test(line)) addCommand({ cmd: "a console block", machine: PS_PROMPT.test(line) });
  } else if (block && !fence) {
    block.text += `\n${line}`;
    addCommand(promptSpan(line));
    ownerLine(line, at);
  }
  if (fenceLine) { fence = !fence; if (!fence) consoleFence = false; return; }
  if (fence) return;
  if (PLACEHOLDER.test(line)) errors.push(`${at}: template placeholder ${line.match(PLACEHOLDER)[0]} left in the card`);
  const r = line.match(/\*\*Agent run:\*\*\s*(.*)$/i);
  if (r) {
    const v = r[1].split(/\s+\*\*/)[0].trim();
    if (RUN_LINK.test(v) && !PLACEHOLDER.test(v)) run = true;
  }
  const row = line.match(ROW);
  if (!row) return;
  const ticked = row[1] !== " ";
  const who = row[2].match(WHO);
  if (!who) { errors.push(`${at}: row says neither (agent: <spec file>) nor (owner: <reason>)`); return; }
  if (who[1].toLowerCase() === "owner" && who[2].trim().split(/[\s,;]/)[0].toLowerCase() !== "taste") {
    block = { at, text: row[2], cmd: null, machine: false };
    addCommand(promptSpan(row[2]));
    waits(at, row[2].slice(who.index + who[0].length).replace(/^\s*[:\-–—]\s*/, ""));
  }
  const kind = who[1].toLowerCase(), value = who[2].trim();
  if (kind === "agent") {
    agent++;
    const spec = value.split(/\s/)[0].replace(/:\d+(:\d+)?$/, "");
    const abs = resolve(root, spec), inside = !relative(root, abs).startsWith("..") && !relative(root, abs).startsWith(sep);
    if (!spec || !SPEC.test(spec)) errors.push(`${at}: agent row names no spec file (*.spec.ts): "${value}"`);
    else if (!inside) errors.push(`${at}: agent spec ${spec} is outside the app root ${root}`);
    else if (!isFile(abs)) errors.push(`${at}: agent spec ${spec} not found under ${root}`);
    else if (!relative(root, abs).split(sep).join("/").startsWith("e2e/")) errors.push(`${at}: agent spec ${spec} is not under e2e/; an agent row is a browser test (e2e/*.spec.ts), not a unit test`);
    // the id: "A2 · ", "**A2 · ...**" or "**A2** · "; `**MP4 upload**` is no id
    const head = row[2].replace(/^\*\*/, "");
    const id = head.match(/^A(\d+)(?:\*\*)? ·/);
    const other = !id && head.match(/^([A-Za-z][\w-]*?\d+)(?:\*\*)?(\s*[·:\-–—]\s?)/);
    if (other && /^A\d+$/.test(other[1])) errors.push(`${at}: row id "${other[1]}${other[2]}" needs the separator " · " ("${other[1]} · ..."), the one the test title uses`);
    else if (!id) errors.push(`${at}: agent row has no id (\`A<n> · \`)${other ? `: "${other[1]}" is not one` : ""}; the id is the prefix of its test title`);
    else if (SPEC.test(spec) && inside && isFile(abs) && !readsTest(abs, spec, `A${id[1]}`)) errors.push(`${at}: no test titled "A${id[1]} · ..." in ${spec} (skipped tests and comments do not count); the row id is the test title prefix`);
    if (!ticked) errors.push(`${at}: agent row not ticked; fix the failing spec before the card goes out, do not hand it to the owner`);
  } else {
    owner++;
    const reason = value.split(/[\s,;]/)[0].toLowerCase();
    if (reason === "taste" && ++taste === 2) errors.push(`${at}: a second taste row; taste is one look at the screenshots, the rest are specs to write`);
    if (!OWNER_REASONS.includes(reason)) errors.push(`${at}: owner reason "${value}" is not one of ${OWNER_REASONS.join(", ")}; write a spec for it instead`);
  }
});
endBlock();

if (!run) errors.push(`no "**Agent run:** <link>" line with a URL or path (a URL, a Markdown link, ./path, or a path ending in a file extension or /): link the run the agent rows come from`);
if (agent + owner === 0) errors.push("no checklist rows (- [ ] / - [x])");
if (errors.length) {
  for (const e of errors) console.log(e);
  console.log(`\n${ME}: ${errors.length} violation(s)`);
  process.exit(1);
}
console.log(`${ME}: ok (${agent} agent rows, ${owner} owner rows)`);
