// The data export (#372): each settings button downloads its file, with the usage
// split and the limit readings. Account B; all numbers are made up.
import { readFileSync } from "node:fs";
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

test.use({ storageState: authFile("b") });

let key = "";
test.beforeAll(async () => {
  key = ((await (await post(tokens().b, "/v1/keys", { label: "e2e export" })).json()) as { key: string }).key;
  await post(key, "/v1/telemetry", {
    session_id: "e2e-export",
    project_path: "e2e-moth",
    repo: "e2e-moth",
    model: "claude-opus-5-5",
    counting_version: 2,
    input_tokens: 30,
    output_tokens: 9,
    mcp_servers: ["e2e-mcp"],
    turn_count: 1,
    turn_usage: [[10, 0, 0, 8]],
    usage_buckets: [
      { model: "claude-opus-5-5", input: 10, output: 8 },
      { model: "claude-haiku-5-5", subagent: true, input: 20, output: 1 },
    ],
  });
  await post(key, "/v1/limits", {});
  await post(key, "/v1/limits", {
    session_id: "e2e-export",
    repo: "e2e-moth",
    seven_day: { used_percentage: 12.5, resets_at: Math.floor(Date.now() / 1000) + 100 * 3600 },
  });
});
test.afterAll(async () => {
  await fetch(`${env.apiUrl}/v1/limits`, { method: "DELETE", headers: { authorization: `Bearer ${key}` } });
});

test("X2 · data export: JSON and the three CSV files", async ({ page }) => {
  await page.goto("/settings");
  const download = async (button: string, file: string) => {
    const [d] = await Promise.all([
      page.waitForEvent("download"),
      page.getByRole("link", { name: button, exact: true }).click(),
    ]);
    expect(d.suggestedFilename()).toBe(file);
    return readFileSync(await d.path(), "utf8");
  };

  const json = JSON.parse(await download("Export JSON", "tokenmoth-export.json"));
  const session = json.sessions.find((s: { session_id: string }) => s.session_id === "e2e-export");
  expect(session.old_estimate).toBe(false);
  expect(session.usage.map((u: { model: string; subagent: boolean }) => [u.model, u.subagent])).toEqual([
    ["claude-opus-5-5", false],
    ["claude-haiku-5-5", true],
  ]);
  expect(session.mcp_servers).toEqual(["e2e-mcp"]);
  expect(session.turn_usage).toEqual([[10, 0, 0, 8]]);
  expect(json.account.email).toContain("@");
  expect(json.api_keys.map((k: { label: string }) => k.label)).toContain("e2e export");
  expect(JSON.stringify(json)).not.toContain(key);
  expect(json.limit_readings.map((r: { used_pct: number }) => r.used_pct)).toEqual([12.5]);

  expect(await download("Sessions CSV", "tokenmoth-export.csv")).toMatch(
    /^e2e-export,e2e-moth,claude-opus-5-5,30,9,0,0,.+,false,claude_code_hook$/m,
  );
  expect(await download("Models CSV", "tokenmoth-export-models.csv")).toMatch(
    /^e2e-export,.+,claude-haiku-5-5,true,false,false,20,1,0,0,0,false,claude_code_hook$/m,
  );
  expect(await download("Limits CSV", "tokenmoth-export-limits.csv")).toContain(",seven_day,12.5,");

  await shot(page, "settings.png");
});
