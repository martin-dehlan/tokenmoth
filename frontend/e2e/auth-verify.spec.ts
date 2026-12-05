// #284: the server trusts a session cookie only after Supabase Auth confirmed it
// (getUser()), not because the cookie parses (getSession()). A session revoked
// on the server (sign-out everywhere, a deleted session) keeps a JWT that the
// Rust API still accepts until it expires; the app must not forward it.
//
// Its own account, so revoking its sessions never touches A's or B's.
import { expect } from "@playwright/test";
import { createClient } from "@supabase/supabase-js";
import { test, shot } from "./fixtures";
import { ensureUser, mintSession } from "./session";
import { BASE_URL, env } from "./env";

const REVOKED = "e2e-revoked@tokenmoth.test";

test.describe("revoked session", () => {
  test.use({ storageState: { cookies: [], origins: [] } });

  test("V1 · a session revoked on the server is treated as signed out", async ({ page, context }) => {
    await ensureUser(REVOKED);
    const session = await mintSession(REVOKED);
    await context.addCookies(
      session.cookies.map(({ name, value }) => ({
        name,
        value,
        url: BASE_URL,
        httpOnly: false,
        sameSite: "Lax" as const,
        expires: Math.floor(Date.now() / 1000) + 3600,
      })),
    );

    // Until #291 proxy.ts skipped paths ending in .png, so on this page the
    // server's own check was the only gate (V1 failed on getSession() here).
    // Since #291 the proxy covers it too. Signed in, it shows live data.
    const dotted = "/repo/v1-probe.png";
    await page.goto(dotted);
    await expect(page.getByText(/tokens · last/i).first()).toBeVisible();
    await expect(page.getByText(/demo mode/i)).toHaveCount(0);

    // Signed in: "/" is the dashboard, not the landing page.
    await page.goto("/");
    await expect(page.getByRole("link", { name: "settings" }).first()).toBeVisible();

    // Revoke every session of this user on the server. The access token in the
    // cookie keeps a valid signature and expiry.
    const admin = createClient(env.supabaseUrl, env.secretKey, {
      auth: { autoRefreshToken: false, persistSession: false },
    });
    const { error } = await admin.auth.admin.signOut(session.accessToken, "global");
    expect(error).toBeNull();

    // The Rust API alone would still accept this token (it checks the JWT, not
    // the session); the app must not get that far.
    const api = await fetch(`${env.apiUrl}/v1/repos?since=all`, {
      headers: { Authorization: `Bearer ${session.accessToken}` },
    });
    test.info().annotations.push({ type: "api-alone", description: String(api.status) });

    // First request after the revoke, on that page: it redirects to /login
    // (proxy, since #291) or, if the proxy ever skips it again, shows "not
    // signed in" (getUser() in the page, #284). Never live data. The page's own
    // check alone is pinned by lib/accessToken.test.mjs.
    await page.goto(dotted);
    if (!/\/login/.test(page.url())) {
      await expect(page.getByText(/not signed in/i).first()).toBeVisible();
    }
    await shot(page, "1-revoked-dotted.png");

    await page.goto("/");
    await expect(page.locator('a[href="/login"]').first()).toBeVisible();
    await expect(page.getByRole("link", { name: "settings" })).toHaveCount(0);
    await shot(page, "2-revoked-landing.png");

    for (const path of ["/repo/e2e-alpha", "/settings", "/api/repos?since=all"]) {
      const res = await page.request.get(path, { maxRedirects: 0 });
      expect.soft(res.status(), path).toBe(307);
      expect.soft(res.headers()["location"] ?? "", path).toMatch(/\/login/);
    }
  });
});
