// Run with `npm test`. Pins #302: ?next= after sign-in stays on this site.
import { test } from "node:test";
import assert from "node:assert/strict";
import { safeNext } from "./safeNext.ts";

const kept = [
  ["/", "/"],
  ["/onboarding", "/onboarding"],
  ["/repo/x?since=7d", "/repo/x?since=7d"],
  ["/session/abc#models", "/session/abc#models"],
  ["/repo/a%2Fb", "/repo/a%2Fb"],
];

const refused = [
  null,
  undefined,
  "",
  "settings",
  "//evil.com",
  "/\\evil.com",
  "/\t/evil.com", // ?next=/%09/evil.com (#302)
  "/\n/evil.com",
  "/\r/evil.com",
  "\t//evil.com",
  "https://evil.com",
  "http:/evil.com",
  "javascript:alert(1)",
  "/\u0000/evil.com",
  "/./\t/evil.com",
];

test("safeNext keeps paths on this site", () => {
  for (const [raw, want] of kept) assert.equal(safeNext(raw), want, JSON.stringify(raw));
});

test("safeNext sends anything that could leave the site to /", () => {
  for (const raw of refused) assert.equal(safeNext(raw), "/", JSON.stringify(raw));
});

test("what safeNext returns never resolves to another host", () => {
  for (const raw of [...kept.map(([r]) => r), ...refused]) {
    const out = safeNext(raw);
    assert.equal(new URL(out, "https://tokenmoth.com/auth/callback").host, "tokenmoth.com", JSON.stringify(raw));
  }
});
