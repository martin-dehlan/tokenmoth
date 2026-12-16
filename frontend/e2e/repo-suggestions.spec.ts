// Suggested merges on the dashboard (#230): the card proposes, a click merges,
// "dismiss" hides. Runs as account B with a second spelling of its one repo.
import { expect, type Page } from "@playwright/test";
import { alerts, clearGroups, groupsOf, shot, test, tokens } from "./fixtures";
import { authFile, env } from "./env";

const REPO = "e2e-bravo";
const OTHER = "E2E_Bravo";
const card = (page: Page) => page.getByRole("region", { name: "suggested merges" });
const row = (page: Page, repo: string) => page.locator(`a[href="/repo/${repo}"]`).first();

test.describe("suggested merges", () => {
  test.use({ storageState: authFile("b") });

  test.beforeAll(async () => {
    const auth = { "content-type": "application/json" };
    const keyRes = await fetch(`${env.apiUrl}/v1/keys`, {
      method: "POST",
      headers: { ...auth, authorization: `Bearer ${tokens().b}` },
      body: JSON.stringify({ label: "e2e suggestions" }),
    });
    expect(keyRes.status).toBe(201);
    const { key } = (await keyRes.json()) as { key: string };
    // The usual spelling gets more sessions, so it names the group.
    for (const [i, repo] of [REPO, REPO, OTHER].entries()) {
      const r = await fetch(`${env.apiUrl}/v1/telemetry`, {
        method: "POST",
        headers: { ...auth, authorization: `Bearer ${key}` },
        body: JSON.stringify({ session_id: `e2e-suggest-${i}-${Date.now()}`, project_path: repo, repo, input_tokens: 100 }),
      });
      expect(r.status).toBeLessThan(300);
    }
  });
  test.beforeEach(async () => clearGroups(tokens().b));
  test.afterAll(async () => clearGroups(tokens().b));

  test("U1 · a suggestion changes nothing until it is accepted", async ({ page }) => {
    await page.goto("/");
    await expect(card(page)).toContainText(`${OTHER} into ${REPO}`);
    await expect(row(page, REPO)).toBeVisible();
    await expect(row(page, OTHER)).toBeVisible();
    expect(await groupsOf(tokens().b)).toEqual([]);
    await shot(page, "1-card.png");

    await card(page).getByRole("button", { name: `merge ${OTHER} into ${REPO}` }).click();
    await expect(card(page)).toHaveCount(0);
    await expect(row(page, REPO)).toContainText("grouped · 1 merged");
    await expect(page.getByRole("heading", { name: "repositories" })).toBeFocused();
    await expect.soft(alerts(page)).toHaveCount(0);
    expect(await groupsOf(tokens().b)).toEqual([{ group: REPO, members: [OTHER] }]);
    await shot(page, "2-merged.png");
  });

  test("U2 · a dismissed suggestion stays away after a reload", async ({ page }) => {
    await page.goto("/");
    await card(page).getByRole("button", { name: /^dismiss/ }).click();
    await expect(card(page)).toHaveCount(0);
    await expect(page.getByRole("heading", { name: "repositories" })).toBeFocused();
    await page.reload();
    await expect(row(page, OTHER)).toBeVisible();
    await page.waitForLoadState("networkidle");
    await expect(card(page)).toHaveCount(0);
    expect(await groupsOf(tokens().b)).toEqual([]);
  });

  test("U3 · an expired session says so and changes nothing", async ({ page, context }) => {
    await page.goto("/");
    await expect(card(page)).toBeVisible();
    // Its labels hold repo names: click analytics must skip the whole card.
    await expect(card(page)).toHaveClass(/(^| )ph-no-capture( |$)/);
    await context.clearCookies({ name: /^sb-/ });
    await card(page).getByRole("button", { name: /^merge/ }).click();
    await expect(alerts(page)).toHaveText("Your session has expired. Sign in again.");
    expect(await groupsOf(tokens().b)).toEqual([]);
  });

  test("U4 · phone width and dark theme", async ({ page }) => {
    await page.addInitScript(() => localStorage.setItem("theme", "dark"));
    await page.setViewportSize({ width: 360, height: 800 });
    await page.goto("/");
    await expect(card(page)).toBeVisible();
    const [sw, iw] = await page.evaluate(() => [document.documentElement.scrollWidth, window.innerWidth]);
    expect(sw).toBeLessThanOrEqual(iw);
    await shot(page, "1-phone-dark.png");
  });
});
