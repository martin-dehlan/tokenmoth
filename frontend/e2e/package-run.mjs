#!/usr/bin/env node
// Packages the last run for an owner card: e2e/runs/<date>-<label>/ with one
// JPEG (about 1100 px wide) per step screenshot and rows.txt pointing at them.
// Only step screenshots (shot() in the specs) are packaged, never traces, the
// HTML report or the automatic end-of-test shots. Screenshots show e2e
// accounts only. JPEG needs macOS `sips`; elsewhere the PNG is copied.
//
// A run with card rows but no step screenshot fails and writes nothing: a
// package without its evidence never reads as done.
//
// Usage: node e2e/package-run.mjs <label>     e.g. repo-groups
import { execFileSync } from "node:child_process";
import { copyFileSync, mkdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { basename, dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const label = process.argv[2];
if (!label || !/^[a-z0-9-]+$/.test(label)) {
  console.error("usage: node e2e/package-run.mjs <label>  (lowercase, digits, dashes)");
  process.exit(2);
}
const root = join(dirname(fileURLToPath(import.meta.url)), "..");
const rows = readFileSync(join(root, "test-results", "rows.txt"), "utf8").split("\n");
// The local date: a run late in the evening belongs to that day, not to UTC's.
const d = new Date();
const date = `${d.getFullYear()}-${String(d.getMonth() + 1).padStart(2, "0")}-${String(d.getDate()).padStart(2, "0")}`;
const out = join(root, "e2e", "runs", `${date}-${label}`);
let hasSips = true;
try { execFileSync("sips", ["--help"], { stdio: "ignore" }); } catch { hasSips = false; }

const ROW = /^(?:PASS|FAIL)\s+([A-Z]\d+) · /;
const SHOT = /^\s+(test-results\/.+\/attachments\/(.+)-png-[0-9a-f]+\.png)$/;
// Checked before the folder is replaced, so an earlier package of the day survives.
if (rows.some((l) => ROW.test(l)) && !rows.some((l) => SHOT.test(l))) {
  console.error("package-run: test-results/rows.txt has rows but no step screenshot (shot() in the specs); nothing packaged");
  process.exit(1);
}
rmSync(out, { recursive: true, force: true });
mkdirSync(out, { recursive: true });

let row = "";
const lines = [];
for (const line of rows) {
  const id = line.match(ROW);
  if (id) row = id[1];
  const shot = line.match(SHOT);
  if (!shot) {
    if (!/^\s+test-results\//.test(line)) lines.push(line); // drop automatic shots
    continue;
  }
  const name = `${row}-${shot[2]}`;
  const src = join(root, shot[1]);
  if (hasSips) {
    execFileSync("sips", ["-s", "format", "jpeg", "-s", "formatOptions", "70", "--resampleWidth", "1100", src, "--out", join(out, `${name}.jpg`)], { stdio: "ignore" });
    lines.push(`    ${name}.jpg`);
  } else {
    copyFileSync(src, join(out, `${name}.png`));
    lines.push(`    ${name}.png`);
  }
}
writeFileSync(join(out, "rows.txt"), lines.join("\n"));
console.log(`packaged ${basename(out)}`);
