// Shared by the specs: the test with the console-error fixture, the evidence
// screenshot and the alert locator.
import { expect, test as base, type Page } from "@playwright/test";

export async function shot(page: Page, name: string) {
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
