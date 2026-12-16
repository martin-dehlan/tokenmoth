// Deleting an account in settings removes its data and its Supabase Auth user
// (#328): the old token stops working, the Auth user is gone, and signing in
// again with the same email starts an empty account.
//
// Its own account, created fresh by the row, so A's and B's stay as they are.
import { expect } from "@playwright/test";
import { createClient } from "@supabase/supabase-js";
import { shot, test } from "./fixtures";
import { BASE_URL, env } from "./env";
import { ensureUser, mintSession } from "./session";

const email = "e2e-delete@tokenmoth.test";

function admin() {
  return createClient(env.supabaseUrl, env.secretKey, {
    auth: { autoRefreshToken: false, persistSession: false },
  });
}

function api(token: string, method: string, path: string, body?: unknown) {
  return fetch(`${env.apiUrl}${path}`, {
    method,
    headers: { authorization: `Bearer ${token}`, ...(body ? { "content-type": "application/json" } : {}) },
    body: body ? JSON.stringify(body) : undefined,
  });
}

async function keyCount(token: string) {
  const r = await api(token, "GET", "/v1/keys");
  expect(r.status, "list keys").toBe(200);
  return ((await r.json()) as unknown[]).length;
}

test("X1 · deleting the account in settings also removes its sign-in user", async ({ page }) => {
  await ensureUser(email);
  const s = await mintSession(email);
  const meRes = await api(s.accessToken, "GET", "/v1/me");
  expect(meRes.status).toBe(200);
  expect((await api(s.accessToken, "POST", "/v1/keys", { label: "e2e delete" })).status).toBe(201);
  expect(await keyCount(s.accessToken)).toBeGreaterThan(0);
  const { data: before } = await admin().auth.getUser(s.accessToken);
  const authId = before.user?.id;
  expect(authId, "auth user before the delete").toBeTruthy();

  // The test's own page, so the console-error fixture watches it.
  await page.context().addCookies(
    s.cookies.map(({ name, value }) => ({ name, value, url: BASE_URL, httpOnly: false, sameSite: "Lax" as const })),
  );
  await page.goto("/settings");
  await page.evaluate(() => localStorage.setItem("tm_dismissed_merges", '["a/A"]'));
  await page.getByPlaceholder("DELETE").fill("DELETE");
  await page.getByRole("button", { name: "Delete account permanently" }).click();
  await expect(page).toHaveURL(`${BASE_URL}/`);
  await shot(page, "X1-after-delete.png");
  // Dismissed merge suggestions hold repo names, so they go too.
  expect(await page.evaluate(() => localStorage.getItem("tm_dismissed_merges"))).toBeNull();

  // The Auth user is gone, and with it the session behind the old token.
  const { data: gone, error } = await admin().auth.admin.getUserById(authId!);
  expect(gone.user, "auth user after the delete").toBeNull();
  expect(error?.status).toBe(404);
  expect((await api(s.accessToken, "GET", "/v1/me")).status, "old token").toBe(401);
  // Signed out in the browser: settings sends the visitor to the login page.
  await page.goto("/settings");
  await expect(page).toHaveURL(/\/login/);

  // Signing in again with the same email: a new Auth user, nothing restored.
  await ensureUser(email);
  const again = await mintSession(email);
  const { data: after } = await admin().auth.getUser(again.accessToken);
  expect(after.user?.id).not.toBe(authId);
  expect(await keyCount(again.accessToken), "no keys restored").toBe(0);
});
