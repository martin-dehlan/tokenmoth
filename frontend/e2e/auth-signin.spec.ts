// #298: one sign-in lands on the dashboard, on the host it started from.
//
// Production asked Supabase to return to a callback host that was not on its
// redirect list; Supabase fell back to the Site URL (another host, `/?code=`),
// nothing exchanged the code there, and the visitor had to sign in a second
// time. This row runs the real PKCE flow through the app's /auth/callback once
// and fails if Supabase sends the browser anywhere else.
//
// The OAuth screen is replaced by an email link (session.ts,
// startEmailSignIn); the redirect list check, the code exchange and the
// cookies are the same path the GitHub and Google buttons take.
import { expect } from "@playwright/test";
import { test, shot } from "./fixtures";
import { ensureUser, startEmailSignIn, emailLink } from "./session";

const SIGNIN = "e2e-signin@tokenmoth.test";

test.describe("sign-in", () => {
  test.use({ storageState: { cookies: [], origins: [] } });

  test("S1 · one sign-in from the landing page lands on the dashboard", async ({ page, context }) => {
    await ensureUser(SIGNIN);

    // A guest on the landing page follows its sign-in link.
    await page.goto("/");
    await page.getByRole("link", { name: /sign in/i }).first().click();
    await expect(page).toHaveURL(/\/login$/);
    await expect(page.getByRole("button", { name: "Continue with GitHub" })).toBeVisible();

    // The callback URL the login page builds (app/login/page.tsx).
    const origin = new URL(page.url()).origin;
    const redirectTo = `${origin}/auth/callback?next=${encodeURIComponent("/")}`;
    const verifier = await startEmailSignIn(SIGNIN, redirectTo);
    await context.addCookies(
      verifier.map(({ name, value }) => ({ name, value, url: origin, sameSite: "Lax" as const })),
    );

    // Every main-frame navigation on the way back from Supabase.
    const hops: string[] = [];
    page.on("framenavigated", (f) => f === page.mainFrame() && hops.push(f.url()));
    const callbacks: string[] = [];
    page.on("request", (r) => r.isNavigationRequest() && r.url().includes("code=") && callbacks.push(r.url()));

    await page.goto(await emailLink(SIGNIN));

    // Supabase accepted the callback: the code went to /auth/callback on the
    // same host, never to the Site URL fallback (`/?code=`).
    expect(callbacks.length, "one code redirect").toBe(1);
    const cb = new URL(callbacks[0]);
    expect(cb.origin, "callback host").toBe(origin);
    expect(cb.pathname, "callback path").toBe("/auth/callback");

    // Signed in after this one attempt: the dashboard, not the landing page.
    await expect(page).toHaveURL(`${origin}/`);
    await expect(page.getByRole("link", { name: "settings" }).first()).toBeVisible();
    await expect(page.locator('a[href="/login"]')).toHaveCount(0);
    expect(hops.some((u) => /\/login/.test(u)), "no detour to /login").toBe(false);
    await shot(page, "1-signed-in-once.png");

    // And it stays that way on the next request.
    await page.goto("/settings");
    await expect(page).toHaveURL(/\/settings$/);
    await page.goto("/");
    await expect(page.getByRole("link", { name: "settings" }).first()).toBeVisible();
  });
});
