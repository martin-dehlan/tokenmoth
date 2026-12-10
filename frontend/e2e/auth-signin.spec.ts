// #298: one sign-in lands the visitor signed in, on the host it started from.
//
// Production asked Supabase to return to a callback host that was not on its
// redirect list; Supabase fell back to the Site URL (another host, `/?code=`),
// nothing exchanged the code there, and the visitor had to sign in a second
// time.
//
// What these rows cover: the app side, i.e. the redirectTo each sign-in button
// builds (read from the app's own authorize request), the code exchange in
// /auth/callback, the session cookies on the starting host, plus the local
// stack's auth config. What they cannot cover: production's redirect list and
// Site URL. Those are settings in the Supabase dashboard that no test reads;
// every host that serves the app must be on that list (#298).
//
// The OAuth screen is replaced by an email link (session.ts,
// startEmailSignIn): the app's button starts the flow, its authorize request
// is answered with 204 so the browser stays put, and the redirectTo it carried
// goes into a PKCE email sign-in instead.
import { expect, type BrowserContext, type Page } from "@playwright/test";
import { test, shot } from "./fixtures";
import { ensureUser, startEmailSignIn, startEmailSignIns, emailLink } from "./session";
import { env } from "./env";

const SIGNIN = "e2e-signin@tokenmoth.test";
const SIGNIN_2 = "e2e-signin-2@tokenmoth.test";

/**
 * Clicks a sign-in button and returns the redirectTo the app sent to Supabase,
 * which must point back at the host the visitor is on.
 */
async function appRedirectTo(page: Page, click: () => Promise<void>): Promise<string> {
  const start = new URL(page.url()).origin;
  let redirectTo = "";
  await page.route(`${env.supabaseUrl}/auth/v1/authorize**`, (route) => {
    redirectTo = new URL(route.request().url()).searchParams.get("redirect_to") ?? "";
    return route.fulfill({ status: 204 });
  });
  await click();
  await expect.poll(() => redirectTo, { message: "the app's authorize request" }).not.toBe("");
  await page.unroute(`${env.supabaseUrl}/auth/v1/authorize**`);
  // The browser client tags each flow (#299); the email flow brings its own id.
  const u = new URL(redirectTo);
  expect(u.searchParams.get("sb_flow_id"), "flow id on the app's redirectTo").toBeTruthy();
  u.searchParams.delete("sb_flow_id");
  expect(u.origin, "redirectTo host").toBe(start);
  return u.toString();
}

/** Opens the sign-in mail and checks the code went to the callback on the starting host once. */
async function finishSignIn(
  page: Page,
  context: BrowserContext,
  redirectTo: string,
  { email = SIGNIN, started = false, flowIds = true }: { email?: string; started?: boolean; flowIds?: boolean } = {},
) {
  // The page's origin before the mail opens: the host the visitor started on.
  const origin = new URL(page.url()).origin;
  if (!started) {
    const verifier = await startEmailSignIn(email, redirectTo, { flowIds });
    await context.addCookies(
      verifier.map(({ name, value }) => ({ name, value, url: origin, sameSite: "Lax" as const })),
    );
  }

  const codeHops: string[] = [];
  const hops: string[] = [];
  page.on("request", (r) => {
    if (!r.isNavigationRequest() || r.frame() !== page.mainFrame()) return;
    hops.push(r.url());
    if (new URL(r.url()).searchParams.has("code")) codeHops.push(r.url());
  });

  await page.goto(await emailLink(email));

  // Supabase accepted the callback: the code went to /auth/callback on the
  // starting host, never to the Site URL fallback (`/?code=`).
  expect(codeHops.length, "one code redirect").toBe(1);
  const cb = new URL(codeHops[0]);
  expect(cb.origin, "callback host").toBe(origin);
  expect(cb.pathname, "callback path").toBe("/auth/callback");
  expect(hops.some((u) => new URL(u).pathname === "/login"), "no detour to /login").toBe(false);

  // The session cookie sits host-only on the starting host (#192). On loopback
  // an IP host cannot carry a Domain; this bites once a hosted preview runs.
  const host = new URL(origin).hostname;
  const session = (await context.cookies(origin)).filter((c) => /^sb-.+-auth-token(\.\d+)?$/.test(c.name));
  expect(session.length, "session cookie").toBeGreaterThan(0);
  for (const c of session) expect(c.domain, `${c.name} host-only`).toBe(host);
  return origin;
}

test.describe("sign-in", () => {
  test.use({ storageState: { cookies: [], origins: [] } });

  test("S1 · one sign-in from the landing page's sign-in link lands on the dashboard", async ({ page, context }) => {
    await ensureUser(SIGNIN);
    await page.goto("/");
    await page.getByRole("link", { name: /sign in/i }).first().click();
    await expect(page).toHaveURL(/\/login$/);

    const redirectTo = await appRedirectTo(page, () =>
      page.getByRole("button", { name: "Continue with GitHub" }).click(),
    );
    expect(new URL(redirectTo).pathname).toBe("/auth/callback");
    expect(new URL(redirectTo).searchParams.get("next")).toBe("/");

    const origin = await finishSignIn(page, context, redirectTo);
    await expect(page).toHaveURL(`${origin}/`);
    await expect(page.getByRole("link", { name: "settings" }).first()).toBeVisible();
    await expect(page.locator('a[href="/login"]')).toHaveCount(0);
    await shot(page, "1-signed-in-once.png");

    // And it stays that way on the next requests.
    await page.goto("/settings");
    await expect(page).toHaveURL(/\/settings$/);
    await page.goto("/");
    await expect(page.getByRole("link", { name: "settings" }).first()).toBeVisible();
  });

  test("S2 · one sign-in from the landing page's get-key button lands on onboarding", async ({ page, context }) => {
    await ensureUser(SIGNIN);
    await page.goto("/");

    const redirectTo = await appRedirectTo(page, () =>
      page.getByRole("button", { name: "Get your key with GitHub" }).click(),
    );
    expect(new URL(redirectTo).pathname).toBe("/auth/callback");
    expect(new URL(redirectTo).searchParams.get("next")).toBe("/onboarding");

    const origin = await finishSignIn(page, context, redirectTo);
    await expect(page).toHaveURL(`${origin}/onboarding`);
    await shot(page, "2-onboarding-once.png");

    // Signed in: a gated page opens instead of sending the visitor to /login.
    await page.goto("/settings");
    await expect(page).toHaveURL(/\/settings$/);
  });

  test("S3 · of two sign-ins started in one browser, the first one still finishes", async ({ page, context }) => {
    // Two tabs share one cookie jar: the second flow's verifier replaces the
    // classic one, so a callback that ignores the flow id (`sb_flow_id`)
    // exchanges the first flow's code with the wrong verifier (#299).
    await ensureUser(SIGNIN);
    await ensureUser(SIGNIN_2);
    await page.goto("/");
    const origin = new URL(page.url()).origin;
    const redirectTo = `${origin}/auth/callback?next=${encodeURIComponent("/")}`;
    const verifier = await startEmailSignIns([SIGNIN, SIGNIN_2], redirectTo);
    await context.addCookies(
      verifier.map(({ name, value }) => ({ name, value, url: origin, sameSite: "Lax" as const })),
    );

    await finishSignIn(page, context, redirectTo, { email: SIGNIN, started: true });
    await expect(page).toHaveURL(`${origin}/`);
    await expect(page.getByRole("link", { name: "settings" }).first()).toBeVisible();

    // The used flow's verifier is gone; the second flow's is still there.
    const flowSlots = (await context.cookies(origin)).filter((c) => /-auth-token-flow-[^-]+-code-verifier$/.test(c.name));
    expect(flowSlots.length, "one pending flow left").toBe(1);

    // And the second tab finishes too.
    await finishSignIn(page, context, redirectTo, { email: SIGNIN_2, started: true });
    await expect(page).toHaveURL(`${origin}/`);
    await expect(page.getByRole("link", { name: "settings" }).first()).toBeVisible();
  });

  test("S4 · a sign-in without a flow id (JS from before #299) still finishes", async ({ page, context }) => {
    // A tab that loaded the old JS, or a sign-in started before the deploy,
    // reaches the callback without `sb_flow_id`; the callback then uses the
    // classic verifier, as before.
    await ensureUser(SIGNIN);
    await page.goto("/");
    const origin = new URL(page.url()).origin;
    const redirectTo = `${origin}/auth/callback?next=${encodeURIComponent("/")}`;
    const codeHops: string[] = [];
    page.on("request", (r) => r.isNavigationRequest() && new URL(r.url()).searchParams.has("code") && codeHops.push(r.url()));

    await finishSignIn(page, context, redirectTo, { flowIds: false });
    expect(new URL(codeHops[0]).searchParams.has("sb_flow_id"), "no flow id on the callback").toBe(false);
    await expect(page).toHaveURL(`${origin}/`);
    await expect(page.getByRole("link", { name: "settings" }).first()).toBeVisible();
  });

  test("S5 · a crafted next= after sign-in stays on this site", async ({ page, context }) => {
    // `/\t/evil.com` passed the old raw-string check, and the browser dropped
    // the tab: the Location became `//evil.com` (#302).
    await ensureUser(SIGNIN);
    await page.goto("/");
    const origin = new URL(page.url()).origin;
    const redirectTo = `${origin}/auth/callback?next=${encodeURIComponent("/\t/evil.com")}`;
    const offsite: string[] = [];
    page.on("request", (r) => new URL(r.url()).hostname === "evil.com" && offsite.push(r.url()));
    // Never let a regression actually reach that host.
    await page.route(/^https?:\/\/evil\.com\//, (r) => r.abort());

    await finishSignIn(page, context, redirectTo);
    await expect(page).toHaveURL(`${origin}/`);
    await expect(page.getByRole("link", { name: "settings" }).first()).toBeVisible();
    expect(offsite, "no request to another host").toEqual([]);
  });

  test("S6 · a signed-out deep link returns to that page after sign-in", async ({ page, context }) => {
    // The proxy sent signed-out visitors to /login without next=, so sign-in
    // ended on / instead of the page they opened (#306).
    await ensureUser(SIGNIN);
    const deep = "/settings?since=7d";
    await page.goto(deep);
    await expect(page).toHaveURL(/\/login\?next=/);
    expect(new URL(page.url()).searchParams.get("next")).toBe(deep);
    expect(new URL(page.url()).searchParams.has("since"), "query moved into next").toBe(false);

    const redirectTo = await appRedirectTo(page, () =>
      page.getByRole("button", { name: "Continue with GitHub" }).click(),
    );
    expect(new URL(redirectTo).searchParams.get("next")).toBe(deep);

    const origin = await finishSignIn(page, context, redirectTo);
    await expect(page).toHaveURL(`${origin}${deep}`);
    await shot(page, "6-deep-link-return.png");
  });
});
