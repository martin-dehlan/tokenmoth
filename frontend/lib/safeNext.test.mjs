// Run with `npm test`. Pins #302: ?next= after sign-in stays on this site.
import { test } from "node:test";
import assert from "node:assert/strict";
import { loginErrorPath, loginPath, safeNext } from "./safeNext.ts";

const kept = [
  ["/", "/"],
  ["/onboarding", "/onboarding"],
  ["/repo/x?since=7d", "/repo/x?since=7d"],
  ["/session/abc#models", "/session/abc#models"],
  ["/repo/a%2Fb", "/repo/a%2Fb"],
  // Encoded look-alikes stay encoded in the path: never decoded into `//host`.
  ["/%2F%2Fevil.com", "/%2F%2Fevil.com"],
  ["/%5C/evil.com", "/%5C/evil.com"],
  ["/%09/evil.com", "/%09/evil.com"],
  ["/@evil.com", "/@evil.com"],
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
  // Dot segments that the URL parser folds into a `//host` path.
  "/.//evil.com",
  "/%2e//evil.com",
  "/%2e%2e//evil.com",
  "/.%2e//evil.com",
  "/a/..//evil.com",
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

test("loginPath carries the page a signed-out visitor opened as next (#306)", () => {
  const cases = [
    ["/repo/x", "?since=7d", "/login?next=%2Frepo%2Fx%3Fsince%3D7d"],
    ["/settings", "", "/login?next=%2Fsettings"],
    ["/session/abc", "?a=1&b=2", "/login?next=%2Fsession%2Fabc%3Fa%3D1%26b%3D2"],
    ["/", "?since=7d", "/login?next=%2F%3Fsince%3D7d"],
    // Nothing to return to, or nothing a visitor opens.
    ["/", "", "/login"],
    ["/api/repos", "?since=all", "/login"],
    ["/api", "", "/login"],
    // A path safeNext refuses is dropped, not passed on.
    ["//evil.com", "", "/login"],
  ];
  for (const [path, search, want] of cases) {
    const got = loginPath(path, search);
    assert.equal(got, want, `${path}${search}`);
    if (got !== "/login") {
      const next = new URL(got, "https://tokenmoth.com").searchParams.get("next");
      assert.equal(safeNext(next), path + search, "safeNext keeps it as is");
    }
  }
});

test("loginErrorPath keeps next after a failed callback (#306)", () => {
  assert.equal(loginErrorPath("provider", "/"), "/login?error=provider");
  assert.equal(loginErrorPath("exchange_failed", "/repo/x?since=7d"), "/login?error=exchange_failed&next=%2Frepo%2Fx%3Fsince%3D7d");
  const u = new URL(loginErrorPath("missing_code", "/settings"), "https://tokenmoth.com");
  assert.equal(u.searchParams.get("error"), "missing_code");
  assert.equal(safeNext(u.searchParams.get("next")), "/settings");
});
