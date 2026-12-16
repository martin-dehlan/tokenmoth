// Run with `npm test`. All numbers are made up.
import { test } from "node:test";
import assert from "node:assert/strict";
import { limitParts, limitReset } from "./limits.ts";

const win = (pcts, otherPct = 0) => ({
  usedPct: pcts.reduce((a, p) => a + p, otherPct),
  resetsAt: "2030-01-10T13:00:00Z",
  repos: pcts.map((pct, i) => ({ repo: `r${i}`, pct })),
  otherPct,
});

test("limitParts: largest repo first, what no repo is known for comes last", () => {
  const parts = limitParts(win([2, 0, 20], 30));
  assert.deepEqual(parts.map((p) => [p.name, p.pct]), [["r2", 20], ["r0", 2], ["no repo known", 30]]);
  assert.equal(new Set(parts.map((p) => p.color)).size, 3);
});

test("limitParts: the parts of many repos still add up", () => {
  const w = win([10, 9, 8, 7, 6, 5, 4, 3, 2, 1], 5);
  const parts = limitParts(w);
  assert.equal(parts.length, 10);
  assert.deepEqual([parts[8].name, parts[8].pct, parts[8].detail], ["2 more repos", 3, "r8, r9"]);
  assert.equal(parts.reduce((a, p) => a + p.pct, 0), w.usedPct);
});

test("limitParts: nothing used, no parts", () => {
  assert.deepEqual(limitParts(win([])), []);
});

test("limitReset: the viewer's timezone, and a window that is over", () => {
  const at = "2030-01-10T13:00:00Z";
  const before = Date.parse("2030-01-09T00:00:00Z");
  assert.equal(limitReset(at, "Europe/Berlin", before), "resets Thu, Jan 10, 14:00");
  assert.equal(limitReset(at, "UTC", Date.parse(at)), "ended Thu, Jan 10, 13:00");
  assert.equal(limitReset(at, "Not/AZone", before), "resets Thu, Jan 10, 13:00 UTC");
});
