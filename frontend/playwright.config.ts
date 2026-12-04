// Browser e2e gate (web-release, references/e2e-gate.md). Runs against a
// non-production stack only: a preview built on a dev backend (E2E_BASE_URL),
// or, without E2E_BASE_URL, a local build on :3100 with the local API and the
// local Supabase from e2e/supabase. See e2e/README.md.
import { defineConfig, devices } from "@playwright/test";
import { BASE_URL, LOCAL, assertAppEnvFiles, assertAllowedTarget, env } from "./e2e/env";

assertAllowedTarget();

// Everything the local app and API read is set here, so nothing falls back to
// a value that names production.
const appEnv = {
  NEXT_PUBLIC_SUPABASE_URL: env.supabaseUrl,
  NEXT_PUBLIC_SUPABASE_ANON_KEY: env.publishableKey,
  TOKENMOTH_API_URL: env.apiUrl,
  NEXT_PUBLIC_TOKENMOTH_API_URL: env.apiUrl,
  TOKENMOTH_API_KEY: "",
  TOKENMOTH_ADMIN_TOKEN: "e2e-not-an-admin-token",
  NEXT_PUBLIC_POSTHOG_KEY: "",
  NEXT_PUBLIC_POSTHOG_HOST: "",
  NEXT_TELEMETRY_DISABLED: "1",
};
if (LOCAL) assertAppEnvFiles(Object.keys(appEnv));
const apiEnv = {
  DATABASE_URL: env.databaseUrl,
  SUPABASE_URL: env.supabaseUrl,
  SUPABASE_JWT_SECRET: env.jwtSecret,
  BIND_ADDR: new URL(env.apiUrl).host,
  POSTHOG_KEY: "",
  POSTHOG_HOST: "",
  TOKENMOTH_BOOTSTRAP_KEY: "",
  TOKENMOTH_BOOTSTRAP_EMAIL: "",
  TOKENMOTH_RATE_PER_MIN: "10000",
};

export default defineConfig({
  testDir: "./e2e",
  outputDir: "./test-results",
  fullyParallel: false,
  workers: 1,
  retries: 0,
  timeout: 60_000,
  expect: { timeout: 15_000 },
  reporter: [["list"], ["./e2e/rows-reporter.ts"], ["html", { open: "never", outputFolder: "playwright-report" }]],
  use: {
    baseURL: BASE_URL,
    screenshot: "on",
    trace: "retain-on-failure",
  },
  projects: [
    { name: "setup", testMatch: /.*\.setup\.ts/ },
    {
      name: "chromium",
      use: { ...devices["Desktop Chrome"], channel: "chrome" },
      dependencies: ["setup"],
    },
  ],
  webServer: LOCAL
    ? [
        {
          command: "cargo run -q --locked --manifest-path ../backend/Cargo.toml -p tokenmoth-api",
          url: `${env.apiUrl}/health`,
          env: apiEnv,
          timeout: 600_000,
          reuseExistingServer: false,
          stdout: "ignore",
          stderr: "pipe",
        },
        {
          command: "npm run build && npx next start -H 127.0.0.1 -p 3100",
          url: BASE_URL,
          env: appEnv,
          timeout: 600_000,
          reuseExistingServer: false,
        },
      ]
    : undefined,
});
