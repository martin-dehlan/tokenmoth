// Shared by the specs: the test with the console-error fixture, the evidence
// screenshot, the alert locator and the repo-group reset.
import { readFileSync } from "node:fs";
import { expect, test as base, type Page } from "@playwright/test";
import { env, tokenFile } from "./env";

export async function shot(page: Page, name: string) {
  // Evidence shows the rendered page, never the loading skeleton (app/loading.tsx).
  await expect(page.locator("[data-skeleton]")).toHaveCount(0);
  // Reveal-on-scroll parts (repo gauges) start only in view: scroll through once.
  await page.evaluate(() => window.scrollTo(0, document.documentElement.scrollHeight));
  await page.waitForTimeout(100);
  await page.evaluate(() => window.scrollTo(0, 0));
  // ...and after entrance animations (gauges, chart) have finished.
  await page.waitForFunction(() =>
    document.getAnimations().every((a) => a.playState !== "running" || a.effect?.getTiming().iterations === Infinity),
  );
  const path = test.info().outputPath(name);
  // Runs are committed to a public repo: an API key never shows (onboarding).
  await page.screenshot({ path, fullPage: true, mask: [page.getByText(/tm_\w{8,}/)] });
  await test.info().attach(name, { path, contentType: "image/png" });
}

// Next renders an empty role=alert route announcer on every page.
export const alerts = (page: Page) => page.locator('[role="alert"]:not(#__next-route-announcer__)');

// Console errors and uncaught page errors fail the test they happen in.
export const test = base.extend<{ consoleErrors: string[] }>({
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

export const tokens = () => JSON.parse(readFileSync(tokenFile, "utf8")) as { a: string; b: string };

export async function groupsOf(token: string) {
  const res = await fetch(`${env.apiUrl}/v1/repo-groups`, { headers: { authorization: `Bearer ${token}` } });
  expect(res.status).toBe(200);
  return (await res.json()) as { group: string; members: string[] }[];
}
export async function clearGroups(token: string) {
  for (const g of await groupsOf(token)) {
    await fetch(`${env.apiUrl}/v1/repo-groups/${encodeURIComponent(g.group)}`, {
      method: "DELETE",
      headers: { authorization: `Bearer ${token}` },
    });
  }
}
