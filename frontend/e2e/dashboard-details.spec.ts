// Dashboard details from #268: the chart's peak callout clear of the line
// labels on a phone, "1 session" in the singular, and "active days 0" on a repo
// page with no sessions in the window. One test per row.
import { expect, type Page } from "@playwright/test";
import { clearGroups, shot, test, tokens } from "./fixtures";
import { authFile } from "./env";

type Box = { x: number; y: number; width: number; height: number };
const overlap = (a: Box, b: Box) =>
  a.x < b.x + b.width && b.x < a.x + a.width && a.y < b.y + b.height && b.y < a.y + a.height;

// The drawn glyphs, not the element's box: a box is as tall as the font's line,
// which differs per system font, so two boxes can overlap while the texts stay
// apart (Segoe UI on Windows, #380).
async function inkOf(page: Page, text: RegExp): Promise<Box> {
  const el = page.locator("svg text").filter({ hasText: text }).first();
  await expect(el).toBeVisible();
  return el.evaluate((node) => {
    const t = node as SVGTextElement;
    const ctx = document.createElement("canvas").getContext("2d")!;
    ctx.font = getComputedStyle(t).font;
    const m = ctx.measureText(t.textContent ?? "");
    const box = t.getBoundingClientRect();
    const scale = t.getScreenCTM()!;
    const baseline = scale.f + scale.d * t.y.baseVal.getItem(0).value;
    const top = baseline - scale.d * m.actualBoundingBoxAscent;
    const bottom = baseline + scale.d * m.actualBoundingBoxDescent;
    return { x: box.x, y: top, width: box.width, height: bottom - top };
  });
}

test.describe("account A", () => {
  test.use({ storageState: authFile("a") });
  // e2e-alpha and e2e-beta must be separate rows, whatever another spec left merged.
  test.beforeEach(async () => clearGroups(tokens().a));

  test("D1 · phone chart: the peak callout does not cover the line label", async ({ page }) => {
    await page.setViewportSize({ width: 390, height: 844 });
    await page.goto("/");
    await expect(page.getByText("e2e-alpha").first()).toBeVisible();
    // Measured phone layout, not the 720px server-render fallback (desktop layout,
    // where the label sits right of the last point and never collides).
    await expect(page.locator("svg text").filter({ hasText: /^TOKENS \/ DAY$/ })).toHaveAttribute("text-anchor", "end");
    // A's seed lands on today, so the peak is the last bucket: the case from the issue.
    const peak = await inkOf(page, /^peak /);
    const label = await inkOf(page, /^TOKENS \/ DAY$/);
    // At least 2px of clear space, so near-touching texts fail too.
    const padded = { ...label, y: label.y - 2, height: label.height + 4 };
    expect(overlap(peak, padded), `peak ${JSON.stringify(peak)} vs label ${JSON.stringify(label)}`).toBe(false);
    await shot(page, "phone-chart.png");
  });

  test("D2 · a repo with one session says 1 session", async ({ page }) => {
    await page.goto("/");
    const beta = page.locator('a[href="/repo/e2e-beta"]').first();
    await expect(beta).toBeVisible();
    await expect(beta).toContainText("1 session ·");
    await expect(page.getByText(/\b1 sessions\b/)).toHaveCount(0);
    // Positive control: the plural stays for two.
    await expect(page.locator('a[href="/repo/e2e-alpha"]').first()).toContainText("2 sessions ·");
  });
});

test.describe("account B", () => {
  test.use({ storageState: authFile("b") });

  test("D3 · a repo page without sessions shows active days 0", async ({ page }) => {
    // B has no sessions in e2e-alpha (A's repo).
    await page.goto("/repo/e2e-alpha");
    await expect(page.getByText("token breakdown", { exact: false })).toBeVisible();
    const days = page.locator("li").filter({ hasText: /^active days/ });
    await expect(days).toBeVisible();
    await expect(days).toHaveText(/^active days\s*0$/);
    await shot(page, "empty-repo.png");
  });
});
