// Run with `npm test` (Node 22.18+ / 24 loads the .ts module natively).
import { test } from "node:test";
import assert from "node:assert/strict";
import { readFailure, shownMessage, UserFacingError } from "./fetchError.ts";

const quiet = (fn) => {
  const orig = console.error;
  const logged = [];
  console.error = (...a) => logged.push(a);
  try {
    return { out: fn(), logged };
  } finally {
    console.error = orig;
  }
};

test("a thrown fetch error never reaches the sentence, only the log", () => {
  const err = new Error("connect ECONNREFUSED 10.0.0.7:8080");
  const { out, logged } = quiet(() => readFailure("repos", { thrown: err }));
  assert.equal(out, "the API is unreachable");
  assert.ok(!out.includes("ECONNREFUSED"));
  assert.equal(logged[0][1], err);
});

test("a status code is logged, not shown", () => {
  const { out, logged } = quiet(() => readFailure("dashboard", { status: 502 }));
  assert.equal(out, "the API is unavailable");
  assert.ok(!/\d/.test(out));
  assert.match(logged[0][0], /\[data\] dashboard: API responded 502/);
});

test("401 and 403 read as an expired session", () => {
  for (const status of [401, 403]) {
    const { out } = quiet(() => readFailure("series", { status }));
    assert.equal(out, "your session expired");
  }
});

test("only a UserFacingError shows its own message", () => {
  assert.equal(shownMessage(new UserFacingError("Couldn't merge: pick two repos."), "fallback"), "Couldn't merge: pick two repos.");
  assert.equal(shownMessage(new TypeError("Failed to fetch"), "Couldn't merge right now. Try again."), "Couldn't merge right now. Try again.");
  assert.equal(shownMessage("boom", "fallback"), "fallback");
});
