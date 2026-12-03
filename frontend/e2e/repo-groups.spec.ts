// Repo groups on the dashboard (#258): the owner card "merge two repos, open
// the merged one, unmerge", plus the expired session, the boundary between two
// accounts, signed-out redirects and phone width. One test per card row.
import { readFileSync } from "node:fs";
import { expect, test as base, type Page } from "@playwright/test";
import { authFile, env, tokenFile } from "./env";
import { fmt, total } from "./seed";

const tokens = () => JSON.parse(readFileSync(tokenFile, "utf8")) as { a: string; b: string };

async function groupsOf(token: string) {
  const res = await fetch(`${env.apiUrl}/v1/repo-groups`, { headers: { authorization: `Bearer ${token}` } });
  expect(res.status).toBe(200);
  return (await res.json()) as { group: string; members: string[] }[];
}
async function clearGroups(token: string) {
  for (const g of await groupsOf(token)) {
    await fetch(`${env.apiUrl}/v1/repo-groups/${encodeURIComponent(g.group)}`, {
      method: "DELETE",
      headers: { authorization: `Bearer ${token}` },
    });
  }
}

async function shot(page: Page, name: string) {
  // Evidence shows the rendered page, never the loading skeleton (app/loading.tsx).
  await expect(page.locator(".animate-pulse")).toHaveCount(0);
  // Reveal-on-scroll parts (repo gauges) start only in view: scroll through once.
  await page.evaluate(() => window.scrollTo(0, document.documentElement.scrollHeight));
  await page.waitForTimeout(100);
  await page.evaluate(() => window.scrollTo(0, 0));
  // ...and after entrance animations (gauges, chart) have finished.
  await page.waitForFunction(() =>
    document.getAnimations().every((a) => a.playState !== "running" || a.effect?.getTiming().iterations === Infinity),
  );
  const path = test.info().outputPath(name);
  await page.screenshot({ path, fullPage: true });
  await test.info().attach(name, { path, contentType: "image/png" });
}

// Next renders an empty role=alert route announcer on every page.
const alerts = (page: Page) => page.locator('[role="alert"]:not(#__next-route-announcer__)');

const row = (page: Page, repo: string) => page.locator(`a[href="/repo/${repo}"]`).first();

// Console errors and uncaught page errors fail the test they happen in.
const test = base.extend<{ consoleErrors: string[] }>({
  consoleErrors: [
    async ({ page }, use) => {
      const errors: string[] = [];
      page.on("console", (m) => m.type() === "error" && errors.push(m.text()));
      page.on("pageerror", (e) => errors.push(e.message));
      await use(errors);
      expect.soft(errors, "console errors").toEqual([]);
    },
    { auto: true },
  ],
});

test.describe("account A", () => {
  test.use({ storageState: authFile("a") });
  test.beforeEach(async () => clearGroups(tokens().a));

  test("G1 · merge two repos into one row", async ({ page }) => {
    await page.goto("/");
    // Positive control: both repos are their own rows with their own totals.
    await expect(row(page, "e2e-alpha")).toBeVisible();
    await expect(row(page, "e2e-beta")).toBeVisible();
    await expect(row(page, "e2e-alpha")).toContainText(fmt(total("e2e-alpha")));
    await expect(row(page, "e2e-beta")).toContainText(fmt(total("e2e-beta")));
    await shot(page, "1-before.png");

    await page.getByRole("button", { name: "merge…" }).click();
    await page.locator("label", { hasText: "e2e-alpha" }).getByRole("checkbox").check();
    await page.locator("label", { hasText: "e2e-beta" }).getByRole("checkbox").check();
    const merged = page.waitForResponse((r) => r.url().endsWith("/api/repo-groups") && r.request().method() === "POST");
    await page.getByRole("button", { name: "merge", exact: true }).click();
    expect.soft((await merged).status(), "POST /api/repo-groups").toBe(204);

    const g = row(page, "e2e-alpha");
    await expect.soft(g).toContainText("grouped · 1 merged");
    await expect.soft(g).toContainText(fmt(total("e2e-alpha") + total("e2e-beta")));
    await expect.soft(page.locator('a[href="/repo/e2e-beta"]')).toHaveCount(0);
    await expect.soft(alerts(page)).toHaveCount(0);
    expect.soft(await groupsOf(tokens().a)).toEqual([{ group: "e2e-alpha", members: ["e2e-beta"] }]);
    await shot(page, "2-merged.png");

    // The member is listed and opens its own page.
    await page.getByRole("button", { name: "show 1 merged repo" }).click();
    await page.locator('a[href="/repo/e2e-beta"]').click();
    await expect(page).toHaveURL(/\/repo\/e2e-beta$/);
    await expect.soft(page.getByText("merged into")).toBeVisible();
    await expect.soft(page.locator('a[href="/repo/e2e-alpha"]').first()).toBeVisible();
    await shot(page, "3-member-page.png");
  });

  test("G2 · unmerge all brings both rows back", async ({ page }) => {
    const r = await fetch(`${env.apiUrl}/v1/repo-groups`, {
      method: "POST",
      headers: { authorization: `Bearer ${tokens().a}`, "content-type": "application/json" },
      body: JSON.stringify({ group: "e2e-alpha", repos: ["e2e-beta"] }),
    });
    expect(r.status).toBe(204);

    await page.goto("/repo/e2e-alpha");
    await expect(page.getByText("grouped · 1 repo")).toBeVisible();
    await shot(page, "1-group-page.png");
    const del = page.waitForResponse((res) => res.url().includes("/api/repo-groups/") && res.request().method() === "DELETE");
    await page.getByRole("button", { name: "unmerge all" }).click();
    expect.soft((await del).status(), "DELETE /api/repo-groups/e2e-alpha").toBe(204);

    await expect(page).toHaveURL(/\/$/);
    await expect(row(page, "e2e-alpha")).toBeVisible();
    await expect(row(page, "e2e-beta")).toBeVisible();
    await expect.soft(row(page, "e2e-alpha")).toContainText(fmt(total("e2e-alpha")));
    await expect.soft(row(page, "e2e-beta")).toContainText(fmt(total("e2e-beta")));
    await expect.soft(row(page, "e2e-alpha")).not.toContainText("grouped");
    expect.soft(await groupsOf(tokens().a)).toEqual([]);
    await shot(page, "2-unmerged.png");
  });

  test("G3 · merge with an expired session says so and changes nothing", async ({ page, context }) => {
    await page.goto("/");
    await page.getByRole("button", { name: "merge…" }).click();
    await page.locator("label", { hasText: "e2e-alpha" }).getByRole("checkbox").check();
    await page.locator("label", { hasText: "e2e-gamma" }).getByRole("checkbox").check();
    // Only the Supabase session: a preview bypass cookie stays.
    await context.clearCookies({ name: /^sb-/ });
    const post = page.waitForResponse((r) => r.url().endsWith("/api/repo-groups") && r.request().method() === "POST");
    await page.getByRole("button", { name: "merge", exact: true }).click();
    await post;

    await expect.soft(alerts(page)).toHaveText("Your session has expired. Sign in again.");
    expect.soft(await groupsOf(tokens().a)).toEqual([]);
    await shot(page, "1-expired.png");
  });

  test("G4 · phone width has no horizontal scroll", async ({ page }) => {
    await page.setViewportSize({ width: 390, height: 844 });
    for (const path of ["/", "/repo/e2e-alpha"]) {
      await page.goto(path);
      await expect(page.getByText("e2e-alpha").first()).toBeVisible();
      const [sw, iw] = await page.evaluate(() => [document.documentElement.scrollWidth, window.innerWidth]);
      expect.soft(sw, `${path} scrollWidth`).toBeLessThanOrEqual(iw);
      await shot(page, path === "/" ? "phone-dashboard.png" : `phone${path.replace(/\W+/g, "-")}.png`);
    }
  });
});

test.describe("account A, fresh session", () => {
  test.use({ storageState: authFile("a") });

  test("G7 · a session that just ended renders without a hydration error", async ({ page }) => {
    // relativeTime() shows seconds under a minute: server and browser render
    // different text unless the live time is exempt (fix 6cd7385). The
    // consoleErrors fixture fails this row on React error #418.
    const keyRes = await fetch(`${env.apiUrl}/v1/keys`, {
      method: "POST",
      headers: { authorization: `Bearer ${tokens().a}`, "content-type": "application/json" },
      body: JSON.stringify({ label: "e2e fresh" }),
    });
    expect(keyRes.status, "POST /v1/keys").toBe(201);
    const { key } = (await keyRes.json()) as { key: string };
    const r = await fetch(`${env.apiUrl}/v1/telemetry`, {
      method: "POST",
      headers: { authorization: `Bearer ${key}`, "content-type": "application/json" },
      body: JSON.stringify({ session_id: `e2e-fresh-${Date.now()}`, project_path: "e2e-gamma", repo: "e2e-gamma", input_tokens: 1 }),
    });
    expect(r.status).toBeLessThan(300);
    // Hydrate well over a second after the server render, so the seconds differ.
    await page.route("**/_next/static/chunks/**", async (route) => {
      await new Promise((ok) => setTimeout(ok, 1500));
      await route.continue();
    });
    await page.goto("/");
    await expect(row(page, "e2e-gamma")).toBeVisible();
    await expect(row(page, "e2e-gamma")).toContainText(/\d+s ago/);
    await page.waitForLoadState("networkidle");
    await shot(page, "1-fresh.png");
  });
});

test.describe("account B", () => {
  test.use({ storageState: authFile("b") });

  test("G5 · another account never sees or changes A's groups", async ({ page }) => {
    const a = tokens().a;
    await clearGroups(a);
    const r = await fetch(`${env.apiUrl}/v1/repo-groups`, {
      method: "POST",
      headers: { authorization: `Bearer ${a}`, "content-type": "application/json" },
      body: JSON.stringify({ group: "e2e-alpha", repos: ["e2e-beta"] }),
    });
    expect(r.status).toBe(204);
    // Positive control: A has the group.
    expect(await groupsOf(a)).toHaveLength(1);

    await page.goto("/");
    await expect(row(page, "e2e-bravo")).toBeVisible();
    await expect.soft(page.locator('a[href^="/repo/e2e-alpha"], a[href^="/repo/e2e-beta"]')).toHaveCount(0);
    await shot(page, "1-b-dashboard.png");

    // Through the app's own routes, with B's cookies.
    const list = await page.request.get("/api/repo-groups");
    expect.soft(list.status()).toBe(200);
    expect.soft(await list.json()).toEqual([]);
    const del = await page.request.delete("/api/repo-groups/e2e-alpha", { maxRedirects: 0 });
    expect.soft(del.status(), "B deletes A's group").toBe(404);
    expect.soft(await groupsOf(a), "A's group survives").toEqual([{ group: "e2e-alpha", members: ["e2e-beta"] }]);

    // A's repo page shows B nothing of A's.
    const res = await page.goto("/repo/e2e-alpha");
    expect.soft(res?.status(), "B opens A's repo page").toBe(200);
    // Terminal state first: the page has rendered (not the loading skeleton).
    await expect(page.getByText("/e2e-alpha")).toBeVisible();
    await expect(page.getByText("token breakdown", { exact: false })).toBeVisible();
    await expect.soft(page.getByText(fmt(total("e2e-alpha")))).toHaveCount(0);
    await expect.soft(page.getByText("grouped · 1 repo")).toHaveCount(0);
    await expect.soft(page.locator('a[href="/repo/e2e-beta"]')).toHaveCount(0);
    await shot(page, "2-b-on-a-repo.png");

    await clearGroups(a);
  });
});

test.describe("signed out", () => {
  test.use({ storageState: { cookies: [], origins: [] } });

  test("G6 · gated pages and routes send a signed-out visitor to sign-in", async ({ page }) => {
    // "/" is the public landing page; it never shows a dashboard signed out.
    await page.goto("/");
    await expect(page.locator('a[href="/login"]').first()).toBeVisible();
    await expect.soft(page.locator('a[href^="/repo/"]')).toHaveCount(0);
    await shot(page, "0-landing.png");
    for (const path of ["/repo/e2e-alpha", "/settings", "/api/repo-groups"]) {
      const res = await page.request.get(path, { maxRedirects: 0 });
      expect.soft(res.status(), path).toBe(307);
      expect.soft(res.headers()["location"] ?? "", path).toMatch(/\/login/);
    }
    await page.goto("/repo/e2e-alpha");
    await expect(page).toHaveURL(/\/login/);
    await shot(page, "1-login.png");
  });
});
