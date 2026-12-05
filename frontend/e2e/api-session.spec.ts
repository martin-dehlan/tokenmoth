// The Rust API checks the Supabase session behind a dashboard JWT, not only the
// JWT's signature and expiry: once the session is revoked on the server (sign-out
// everywhere, an admin revoke), its still-unexpired access token gets 401. Real
// Supabase Auth and the real auth.sessions table, which the API's db_tests stub.
//
// Its own account, so revoking its sessions never touches A's or B's.
import { expect } from "@playwright/test";
import { createClient } from "@supabase/supabase-js";
import { test } from "./fixtures";
import { ensureUser, mintSession } from "./session";
import { env } from "./env";

test("A1 · the API refuses a token whose session was revoked", async () => {
  const email = "e2e-api-revoke@tokenmoth.test";
  await ensureUser(email);
  const s = await mintSession(email);
  const get = (path: string) =>
    fetch(`${env.apiUrl}${path}`, { headers: { Authorization: `Bearer ${s.accessToken}` } });
  for (const p of ["/v1/me", "/v1/repos?since=all"]) expect((await get(p)).status, p).toBe(200);
  const admin = createClient(env.supabaseUrl, env.secretKey, {
    auth: { autoRefreshToken: false, persistSession: false },
  });
  expect((await admin.auth.admin.signOut(s.accessToken, "global")).error).toBeNull();
  for (const p of ["/v1/me", "/v1/repos?since=all", "/v1/repo-groups"]) {
    const r = await get(p);
    expect(r.status, p).toBe(401);
    test.info().annotations.push({ type: p, description: `${r.status} ${await r.text()}` });
  }
});
