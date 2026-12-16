// What the app writes in the browser must match section 3 of the privacy page.
import { expect } from "@playwright/test";
import { test } from "./fixtures";
import { authFile } from "./env";

const tz = (cookies: { name: string }[]) => cookies.filter((c) => c.name === "tz").length;

test("P1 · a visitor who never signs in gets no cookie and no storage entry", async ({ page, context }) => {
  for (const path of ["/", "/en/datenschutz", "/de/datenschutz"]) {
    await page.goto(path);
    await page.waitForLoadState("networkidle");
  }
  expect(await context.cookies()).toEqual([]);
  expect(await page.evaluate(() => [...Object.keys(localStorage), ...Object.keys(sessionStorage)])).toEqual([]);
});

test.describe("signed in", () => {
  test.use({ storageState: authFile("a") });

  test("P2 · the dashboard remembers the time zone", async ({ page, context }) => {
    await context.clearCookies({ name: "tz" });
    await page.goto("/");
    await expect.poll(async () => tz(await context.cookies())).toBe(1);
  });
});
