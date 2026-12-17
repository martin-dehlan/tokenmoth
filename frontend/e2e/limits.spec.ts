// The weekly and 5-hour limit per repo (#346): not turned on, on without numbers,
// the split, and off again. Account B; all percentages are made up.
import { expect } from "@playwright/test";
import { shot, test, tokens } from "./fixtures";
import { authFile, env } from "./env";

const call = async (method: string, token: string, path: string, body?: unknown) => {
  const r = await fetch(`${env.apiUrl}${path}`, {
    method,
    headers: { authorization: `Bearer ${token}`, "content-type": "application/json" },
    body: body === undefined ? undefined : JSON.stringify(body),
  });
  expect(r.status, `${method} ${path}`).toBeLessThan(300);
  return r;
};

const inHours = (h: number) => Math.floor(Date.now() / 1000) + h * 3600;
const resets = { five_hour: inHours(3), seven_day: inHours(100) };
const reading = (session: string, repo: string, five: number, week: number) => ({
  session_id: `e2e-limits-${session}`,
  repo,
  five_hour: { used_percentage: five, resets_at: resets.five_hour },
  seven_day: { used_percentage: week, resets_at: resets.seven_day },
});

test.use({ storageState: authFile("b") });

let key = "";
test.beforeAll(async () => {
  key = ((await (await call("POST", tokens().b, "/v1/keys", { label: "e2e limits" })).json()) as { key: string }).key;
  await call("DELETE", key, "/v1/limits");
});
test.afterAll(() => call("DELETE", key, "/v1/limits"));

test("L1 · limits per repo: not turned on, no numbers yet, the split, off again", async ({ page }) => {
  const section = page.locator("section").filter({ has: page.getByRole("heading", { name: "limits by repository" }) });

  await page.goto("/");
  await expect(section).toContainText("Not turned on.");
  await expect(section).toContainText(/tokenmoth@latest limits on --api-url http/);
  await shot(page, "off.png");

  await call("POST", key, "/v1/limits", {});
  await page.reload();
  await expect(section).toContainText("Turned on, no numbers yet.");
  await shot(page, "no-numbers.png");

  await call("POST", key, "/v1/limits", reading("one", "e2e-moth", 4, 12));
  await call("POST", key, "/v1/limits", reading("one", "e2e-moth", 22, 35));
  await call("POST", key, "/v1/limits", reading("two", "e2e-a-repository-with-a-rather-long-name-indeed", 22, 35));
  await call("POST", key, "/v1/limits", reading("two", "e2e-a-repository-with-a-rather-long-name-indeed", 31, 44));
  await page.reload();
  await expect(section).toContainText("weekly limit 44% used");
  await expect(section).toContainText("5-hour limit 31% used");
  const weekly = section.locator("ul").first().locator("li");
  await expect(weekly).toHaveText([
    "e2e-moth23%",
    "e2e-a-repository-with-a-rather-long-name-indeed9%",
    "no repo known12%",
  ]);
  await expect(section).toContainText(/estimate[^]*outside Claude Code/);
  await expect(section).toContainText(/resets \w{3}, \w{3} \d/);
  await shot(page, "split.png");

  await page.emulateMedia({ colorScheme: "dark" });
  await page.reload();
  await shot(page, "split-dark.png");
  await page.setViewportSize({ width: 360, height: 780 });
  const width = await page.evaluate(() => document.documentElement.scrollWidth);
  expect(width, "no sideways scroll at 360 px").toBeLessThanOrEqual(360);
  await shot(page, "split-phone.png");

  await call("DELETE", key, "/v1/limits");
  await page.reload();
  await expect(section).toContainText("Not turned on.");
  await shot(page, "off-phone.png");
});
