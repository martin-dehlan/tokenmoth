// Corrected totals (#344): the share of subagents, the mark on sessions an older
// CLI counted, and how importing again clears it. One test per row. Account B,
// with its own repos, so the numbers other specs read stay as seeded.
import { expect } from "@playwright/test";
import { shot, test, tokens } from "./fixtures";
import { authFile, env } from "./env";

const post = async (token: string, path: string, body: unknown) => {
  const r = await fetch(`${env.apiUrl}${path}`, {
    method: "POST",
    headers: { authorization: `Bearer ${token}`, "content-type": "application/json" },
    body: JSON.stringify(body),
  });
  expect(r.status, path).toBeLessThan(300);
  return r;
};

// Fixed ids: the setup deletes the accounts' data first, and a failed test starts a
// new worker, which would get other ids from a clock.
const session = (id: string) => ({
  session_id: `e2e-totals-${id}`,
  project_path: "e2e-totals",
  repo: "e2e-totals",
  model: "claude-opus-5-5",
});
// Made-up numbers. Main thread 1.0M tokens, subagents 250K (20%).
const bucket = { fast: false, over_100k: false, cache_read: 0, cache_write_1h: 0 };
const corrected = (id: string) => ({
  ...session(id),
  input_tokens: 300_000,
  cache_read_input_tokens: 0,
  cache_creation_input_tokens: 800_000,
  output_tokens: 150_000,
  baseline_tokens: 400_000,
  turn_count: 2,
  turn_usage: [
    [100_000, 0, 300_000, 50_000],
    [100_000, 0, 400_000, 50_000],
  ],
  counting_version: 2,
  usage_buckets: [
    { ...bucket, model: "claude-opus-5-5", subagent: false, input: 200_000, cache_write_5m: 700_000, output: 100_000 },
    { ...bucket, model: "claude-sonnet-9", subagent: true, input: 100_000, cache_write_5m: 100_000, output: 50_000 },
  ],
});
// The same session as an older CLI sends it: more tokens, no subagents.
const old = (id: string) => ({ ...session(id), input_tokens: 400_000, cache_creation_input_tokens: 1_400_000, output_tokens: 200_000 });

test.use({ storageState: authFile("b") });

let key = "";
test.beforeAll(async () => {
  key = ((await (await post(tokens().b, "/v1/keys", { label: "e2e totals" })).json()) as { key: string }).key;
});

test("T1 · an old estimate is marked, importing it again corrects it and adds nothing", async ({ page }) => {
  await post(key, "/v1/telemetry", old("one"));
  const row = page.locator(`a[href="/session/${session("one").session_id}"]`);

  await page.goto("/repo/e2e-totals");
  await expect(row).toContainText("old estimate");
  await expect(row).toContainText("2.0M tok");
  await page.goto(`/session/${session("one").session_id}`);
  await expect(page.getByText("old estimate", { exact: true })).toBeVisible();

  await post(key, "/v1/telemetry", corrected("one"));
  // An older CLI on a second machine does not bring the estimate back.
  await post(key, "/v1/telemetry", old("one"));
  await page.goto("/repo/e2e-totals");
  await expect(row).toContainText("1.3M tok");
  await expect(row).not.toContainText("old estimate");
  await expect(page.locator("li").filter({ hasText: /^sessions/ })).toHaveText(/^sessions\s*1$/);
});

test("T2 · the dashboard shows the subagents' share, the notice and the price note", async ({ page }) => {
  await post(key, "/v1/telemetry", old("two"));
  await page.goto("/");
  const notice = page.getByRole("region", { name: "old estimates" });
  // The seeded sessions have no counting version either.
  await expect(notice).toContainText(/^\d+ sessions are old estimates\./);
  await notice.getByText("Count again from your transcripts").click();
  await expect(notice).toContainText(/setup --api-url \S+ && .* backfill --api-url/);
  await expect(page.locator("li").filter({ hasText: /^subagents/ })).toContainText(/% · \$/);
  await expect(page.getByText(/Not on the list: claude-sonnet-9\b/)).toBeVisible();
  await shot(page, "dashboard.png");
  await page.setViewportSize({ width: 360, height: 780 });
  const width = await page.evaluate(() => document.documentElement.scrollWidth);
  expect(width, "no sideways scroll at 360 px").toBeLessThanOrEqual(360);
  await shot(page, "dashboard-phone.png");
});

test("T3 · a session shows its subagents and a cost anatomy of the main thread", async ({ page }) => {
  await post(key, "/v1/telemetry", corrected("three"));
  await page.goto(`/session/${session("three").session_id}`);
  await expect(page.locator("li").filter({ hasText: /^subagents/ })).toContainText("20% · 250.0K");
  await expect(page.getByText(/main thread, without subagents/)).toBeVisible();
  await shot(page, "session.png");
  await page.goto("/repo/e2e-totals");
  await shot(page, "repo.png");
  await page.emulateMedia({ colorScheme: "dark" });
  await page.reload();
  await shot(page, "repo-dark.png");
  await page.setViewportSize({ width: 360, height: 780 });
  const width = await page.evaluate(() => document.documentElement.scrollWidth);
  expect(width, "no sideways scroll at 360 px").toBeLessThanOrEqual(360);
  await shot(page, "repo-phone.png");
});
