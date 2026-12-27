// Browser e2e gate (web-release, references/e2e-gate.md). Runs on the local
// stack only (allow list in e2e/env.ts): a local build on :3100 with the local
// API and the local Supabase from e2e/supabase. Preview runs come with #266.
// See e2e/README.md.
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
  NEXT_PUBLIC_POSTHOG_KEY: "",
  NEXT_PUBLIC_POSTHOG_HOST: "",
  NEXT_TELEMETRY_DISABLED: "1",
};
if (LOCAL) assertAppEnvFiles(Object.keys(appEnv));
const apiEnv = {
  DATABASE_URL: env.databaseUrl,
  SUPABASE_URL: env.supabaseUrl,
  SUPABASE_JWT_SECRET: env.jwtSecret,
  // The local stack's throwaway secret key: DELETE /v1/me deletes the Auth user (#328).
  SUPABASE_SECRET_KEY: env.secretKey,
  BIND_ADDR: new URL(env.apiUrl).host,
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
      // *.test.mjs in e2e/ are the tool tests of `npm test`, not browser specs.
      testMatch: /.*\.spec\.ts/,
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
