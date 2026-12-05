// Run with `npm test`. Pins #284: a token is handed out only after getUser().
import { test } from "node:test";
import assert from "node:assert/strict";
import { accessTokenOf } from "./accessToken.ts";

// A cookie that parses (getSession() has a session) but that Supabase Auth
// rejects or accepts, as getUser() answers.
function client({ user, error = null, token = "cookie-token" }) {
  const calls = [];
  return {
    calls,
    auth: {
      async getUser() {
        calls.push("getUser");
        return { data: { user }, error };
      },
      async getSession() {
        calls.push("getSession");
        return { data: { session: token ? { access_token: token } : null } };
      },
    },
  };
}

test("a session Supabase Auth rejects gives no token, though the cookie parses", async () => {
  const c = client({ user: null, error: { status: 403, code: "session_not_found" } });
  assert.equal(await accessTokenOf(c), null);
  assert.deepEqual(c.calls, ["getUser"]);
});

test("no user and no error (no cookie) gives no token", async () => {
  assert.equal(await accessTokenOf(client({ user: null, token: null })), null);
});

test("a verified user gives the session's token, checked first", async () => {
  const c = client({ user: { id: "u1" } });
  assert.equal(await accessTokenOf(c), "cookie-token");
  assert.deepEqual(c.calls, ["getUser", "getSession"]);
});

test("a verified user without a session token gives null, not an empty string", async () => {
  assert.equal(await accessTokenOf(client({ user: { id: "u1" }, token: null })), null);
});
