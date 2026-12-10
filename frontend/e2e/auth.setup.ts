// Signs in the two e2e accounts and gives each a known data set through the
// real API: a CLI key from POST /v1/keys, then sessions through POST
// /v1/telemetry, the same path the tokenmoth hook uses.
import { mkdirSync, writeFileSync } from "node:fs";
import { dirname } from "node:path";
import { expect, test as setup } from "@playwright/test";
import { ACCOUNTS, BASE_URL, authFile, env, tokenFile, type Account } from "./env";
import { ensureUser, mintSession } from "./session";
import { SEED } from "./seed";

async function api(token: string, method: string, path: string, body?: unknown) {
  const res = await fetch(`${env.apiUrl}${path}`, {
    method,
    headers: { authorization: `Bearer ${token}`, ...(body ? { "content-type": "application/json" } : {}) },
    body: body ? JSON.stringify(body) : undefined,
  });
  return res;
}

const tokens: Partial<Record<Account, string>> = {};

for (const account of Object.keys(ACCOUNTS) as Account[]) {
  setup(`sign in and seed e2e account ${account}`, async ({ browser }) => {
    const email = ACCOUNTS[account];
    // web-layers-ok: e2e setup on a non-production project, never app code
    await ensureUser(email);
    // Fresh data every run: delete the account (its API data and, since #328,
    // its Auth user), then create it again and seed it.
    // web-layers-ok: e2e setup on a non-production project, never app code
    const old = await mintSession(email);
    expect((await api(old.accessToken, "DELETE", "/v1/me")).status).toBe(204);
    // web-layers-ok: e2e setup on a non-production project, never app code
    await ensureUser(email);
    // web-layers-ok: e2e setup on a non-production project, never app code
    const session = await mintSession(email);
    expect((await api(session.accessToken, "GET", "/v1/me")).status).toBe(200);
    const keyRes = await api(session.accessToken, "POST", "/v1/keys", { label: "e2e seed" });
    expect(keyRes.status).toBe(201);
    const { key } = (await keyRes.json()) as { key: string };
    for (const s of SEED[account]) {
      for (let i = 0; i < s.sessions; i++) {
        const r = await api(key, "POST", "/v1/telemetry", {
          session_id: `e2e-${account}-${s.repo}-${i}-${Date.now()}`,
          project_path: s.repo,
          repo: s.repo,
          model: "claude-sonnet-5-5",
          input_tokens: s.tokensPerSession,
        });
        expect(r.status, `seed ${s.repo}`).toBeLessThan(300);
      }
    }

    // The cookies @supabase/ssr wrote, on the app's host.
    const context = await browser.newContext();
    await context.addCookies(
      session.cookies.map(({ name, value }) => ({
        name,
        value,
        // Host-only on the app's host, as the app's own /auth/callback sets them.
        url: BASE_URL,
        httpOnly: false,
        sameSite: "Lax" as const,
        expires: Math.floor(Date.now() / 1000) + 3600,
      })),
    );
    const page = await context.newPage();
    if (env.bypassSecret) {
      // Protected preview: the bypass cookie lands in the saved state.
      // Headers, not the query string: a URL ends up in failure call logs.
      const r = await context.request.get("/", {
        headers: { "x-vercel-protection-bypass": env.bypassSecret, "x-vercel-set-bypass-cookie": "true" },
        maxRedirects: 0,
      });
      expect(r.status(), "bypass cookie").toBeLessThan(400);
    }
    await page.goto("/");
    // Signed in: the dashboard, not the login page, and the account's own repo.
    await expect(page).not.toHaveURL(/\/login/);
    // Visible only: while the page streams, Next keeps a hidden copy of the
    // resolved rows next to the shown ones, so the bare locator can match two.
    await expect(page.locator(`a[href="/repo/${SEED[account][0].repo}"]`).filter({ visible: true })).toBeVisible();

    mkdirSync(dirname(authFile(account)), { recursive: true });
    await context.storageState({ path: authFile(account) });
    await context.close();

    tokens[account] = session.accessToken;
    writeFileSync(tokenFile, JSON.stringify(tokens), { mode: 0o600 });
  });
}
