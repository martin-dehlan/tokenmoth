// Env for the browser e2e gate. Values come from frontend/.env.e2e.local
// (written by `npm run e2e:keys` for the local stack) or frontend/.env.e2e
// (a hosted non-production stack, for preview runs). Never from a spec.
//
// The gate signs in by minting sessions with the Supabase admin API, so it
// must never point at production: `assertNotProduction` refuses to start
// when any URL names the production project, API or site.
import { existsSync, readFileSync } from "node:fs";
import { join } from "node:path";

const ROOT = join(__dirname, "..");

function loadFile(name: string) {
  const p = join(ROOT, name);
  if (!existsSync(p)) return;
  for (const line of readFileSync(p, "utf8").split(/\r?\n/)) {
    const m = line.match(/^\s*([A-Z0-9_]+)\s*=\s*(.*?)\s*$/);
    if (!m || line.trimStart().startsWith("#")) continue;
    const v = m[2].replace(/^(['"])(.*)\1$/, "$2");
    // The shell wins over the file, so one run can point elsewhere.
    if (process.env[m[1]] === undefined) process.env[m[1]] = v;
  }
}
loadFile(".env.e2e");
loadFile(".env.e2e.local");

function need(name: string): string {
  const v = process.env[name];
  if (!v) throw new Error(`e2e: ${name} is not set (see frontend/.env.e2e.example)`);
  return v;
}

/** Local mode: no E2E_BASE_URL, so Playwright builds and starts the app itself. */
export const LOCAL = !process.env.E2E_BASE_URL;
export const BASE_URL = process.env.E2E_BASE_URL || "http://127.0.0.1:3100";

export const env = {
  supabaseUrl: need("E2E_SUPABASE_URL"),
  anonKey: need("E2E_SUPABASE_ANON_KEY"),
  serviceRoleKey: need("E2E_SUPABASE_SERVICE_ROLE_KEY"),
  apiUrl: process.env.E2E_API_URL || "http://127.0.0.1:18080",
  // Local stack only: the API's database and the HS256 fallback secret.
  databaseUrl: process.env.E2E_DATABASE_URL ?? "",
  jwtSecret: process.env.E2E_SUPABASE_JWT_SECRET ?? "",
  bypassSecret: process.env.VERCEL_AUTOMATION_BYPASS_SECRET ?? "",
};

// Production: the site, its API and the Supabase project behind it.
const PRODUCTION = [/(^|\.)tokenmoth\.com$/i, /^htrizluzxopbizyrfwhg\.supabase\.co$/i, /\.onrender\.com$/i];

export function assertNotProduction() {
  const urls = { E2E_BASE_URL: BASE_URL, E2E_SUPABASE_URL: env.supabaseUrl, E2E_API_URL: env.apiUrl };
  for (const [name, url] of Object.entries(urls)) {
    const host = new URL(url).hostname;
    if (PRODUCTION.some((re) => re.test(host))) {
      throw new Error(`e2e: ${name} points at production (${host}); the gate runs on non-production stacks only`);
    }
  }
  if (env.databaseUrl && /htrizluzxopbizyrfwhg|pooler\.supabase\.com/i.test(env.databaseUrl)) {
    throw new Error("e2e: E2E_DATABASE_URL points at a hosted Supabase database; local runs use the local stack");
  }
}

const PROD_VALUE = /tokenmoth\.com|htrizluzxopbizyrfwhg|onrender\.com/i;

/**
 * Local mode: `next build` / `next start` load these files and fill every name
 * the run leaves unset. Refuse a file that names production, and a name the
 * run does not set itself (it would come from the file).
 */
export function assertAppEnvFiles(setByRun: string[]) {
  for (const f of [".env", ".env.local", ".env.production", ".env.production.local"]) {
    const p = join(ROOT, f);
    if (!existsSync(p)) continue;
    for (const line of readFileSync(p, "utf8").split(/\r?\n/)) {
      const m = line.match(/^\s*(?:export\s+)?([A-Za-z0-9_]+)\s*=\s*(.*)$/);
      if (!m || line.trimStart().startsWith("#")) continue;
      if (PROD_VALUE.test(m[2])) throw new Error(`e2e: frontend/${f} sets ${m[1]} to a production value; move it out for local runs`);
      if (!setByRun.includes(m[1])) throw new Error(`e2e: frontend/${f} sets ${m[1]}, which the run does not override; add it to appEnv in playwright.config.ts`);
    }
  }
}

/** The two e2e accounts. Nobody else signs in with them. */
export const ACCOUNTS = {
  a: "e2e-a@tokenmoth.test",
  b: "e2e-b@tokenmoth.test",
} as const;
export type Account = keyof typeof ACCOUNTS;

export const authFile = (a: Account) => join(ROOT, "e2e", ".auth", `${a}.json`);
export const tokenFile = join(ROOT, "e2e", ".auth", "tokens.json");
